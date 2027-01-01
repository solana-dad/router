//! **The state before a trade** ([`Before`]): for the pools kept by a hash
//! of their address ([`Index::keep_befores`]), the state the index
//! published before the current one, kept with the moment the current one
//! was published at, for the self-check to quote a fill against.
//!
//! The latest state of a pool a transaction traded on is the state after
//! the trade: judging the fill on it measures the fill against itself, and
//! a state older than the one just before it is another pool. The index
//! publishes a pool's state at the boundary of each transaction that wrote
//! one of its accounts, so the state published before the one of a
//! transaction's boundary is the state the transaction found, provided
//! nothing else wrote it in between. A writer late publishes at one
//! boundary what several transactions of a slot wrote: that publish names
//! none of them. What is kept says when that holds,
//! and [`Index::before`] answers only then:
//!
//! - the state of the fill's boundary is found by the transaction's
//!   signature, as the writes name it (`cause`); a provider that does not
//!   name a write's transaction gives no proof ([`NoBefore::NoCause`]);
//! - **another writer of an account the state reads in the slot** makes
//!   the order within the slot the only proof, and none is taken: another
//!   transaction's boundary that published the pool in the slot, the state
//!   before published in the slot itself, or an account the state reads
//!   live (a config) whose bytes moved in the slot, before the
//!   fill's boundary or after it, or in a later slot, which hides whether
//!   the fill's had one, or not held at the look (forgotten and read
//!   again, it keeps no slot): such an account is read as the index holds
//!   it at the look, not only as it was kept at the boundary
//!   ([`NoBefore::OtherWriter`], [`NoBefore::LiveWritten`]). A write that
//!   leaves the account as it was (one a program's call takes writable
//!   and does not change) moves nothing, and the copy stands;
//! - **but a mint of the pool's pair** (which a pool that mints or burns
//!   a side moves at each of its own trades) **and an account the pool
//!   reads as shared** ([`Pool::shared`]: a vault every pool of a mint
//!   reads, which another pool's trade writes at every slot) is kept as it
//!   was before the fill's boundary read it again, the copy the
//!   transaction found, and its writes that moved it
//!   are remembered by slot and transaction: a write of a later slot
//!   leaves that copy the one the fill found, and only another
//!   transaction's write in the fill's slot, before or after its
//!   boundary, gives none, or one that may never have come (a write
//!   remembered and let go for room, the account not held at the look, or
//!   forgotten and read again since);
//! - **but the transaction's own balances before prove its pool's vaults**
//!   ([`Index::before_shown`]): where the pool's two vaults, as its module
//!   names them, are all that any publish of the slot moved (the accounts
//!   the state holds by value compared by bytes, every publish of it in
//!   the slot kept and named by its transaction) and no account it reads
//!   live was written as above, the state before is given with each
//!   vault's amount the one the transaction shows before it. A vault is
//!   so replaced only
//!   where the balance is that account's (its address, its mint, its
//!   owner, its token program) and the amount is all a transfer moves of
//!   it: not a Token-2022 account that withholds a transfer fee, whose
//!   withheld amount moves with each trade and no balance shows;
//! - **or the transactions' places in the slot prove its order** where
//!   the pool's own account moves at every trade: where every publish of
//!   the pool in the slot was kept, named by its transaction and that
//!   transaction's place in the slot ([`TxSeen::index`]), the places rise
//!   in the order the publishes came (or stay, from one boundary of a
//!   transaction to its next), each was on the state the one before it
//!   published (the first on one of an earlier slot), and, where the
//!   module names the pool's vaults, the
//!   transaction's own balances before are those of the state before, the
//!   state before is given as it was published. An account the state
//!   reads live written in the slot gives none, as above;
//! - **on every path**, none is given ([`NoBefore::OtherWriter`]) where a
//!   write of an account the state holds (by value or live), from the
//!   slot the state before was published at to the fill's, was refused as
//!   older than one held, but a vault the balances shown prove; where a transaction told as handing the pool's own account,
//!   writable, to the program that owns it, and not failed, from the slot the state before was
//!   published at (the slot the slot's chain of publishes started on) to
//!   the fill's, has no publish of it kept in its slot: a write
//!   of it that never came moved what no publish shows; and where a hole
//!   in the feed ends past that slot, as the store had told the index at
//!   the fill's boundary or has told it by the look (a hole told after a
//!   boundary can start below its slot): what it lost may be a write of
//!   any account the state holds; and where the state holds an account
//!   the store held unverified at the fill's boundary (written below the
//!   end of a hole whose repair had not read it again, as after a start
//!   from a snapshot, or at a slot the chain left), but a vault the
//!   balances shown prove, though a write of another account it reads
//!   published it past the hole;
//! - **a state before that no transaction published** (the first state
//!   after a start, one read from the node or a snapshot, or the pool's
//!   first state of all) is not proven to be the one the transaction
//!   found ([`NoBefore::Unproven`], [`NoBefore::First`]);
//! - what was not kept, or kept and let go for room, is not answered
//!   ([`NoBefore::NotKept`]).
//!
//! **What is kept** ([`BEFORE`], a fixed part of the ledger of bytes): for
//! each publish of a pool kept, the state before it (one reference to
//! what the index held, the accounts its list holds by value), the
//! accounts it reads live as they were at that boundary (those its pool
//! reads as shared as they were before it), the clock, and
//! the slot and signature of the boundary. The clock a state before is
//! given with is the one written for the fill's slot, where a boundary
//! found it since (the feed can stream a transaction before its slot's
//! clock), else the one held at the fill's boundary, never one of a later
//! slot: behind the chain, as after a session lost, the boundary of a trade
//! finds the clock of slots its feed has not told yet. Past the bound, and
//! past [`BEFORE_SLOTS`] slots, the oldest go first, counted.
//!
//! [`Before`] reads as its module reads a state ([`Accounts`]): what the
//! state held, and the live accounts as they were; a key outside its list
//! is not held, and said ([`Before::read_outside`]): the store holds it as
//! it is now, which is no proof of what it was.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dad_budget::{Bound as Bytes, Ledger, PartId, PartSpec, Tier};
use dad_ingest::BalanceWrite;
#[cfg(doc)]
use dad_ingest::TxSeen;
use dad_search::market::{PoolId, VenueIx};
use dad_store::Store;
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{Account, Accounts, Address, Clock, Held, Pool};

use crate::shared::Shared;
use crate::state::{Bind, Bound, Live, PoolState};
use crate::Index;

/// **The part what is kept is**: fixed, 8 MiB; a router sizes it with
/// its setting `selfcheck.kept_mib`.
pub const BEFORE: PartSpec = PartSpec {
    name: "index.before",
    tier: Tier::Fixed,
    bound: Bytes::Bytes(8 << 20),
};

/// **The part the publishes that wait for their transaction, the refused
/// writes, the writers told and the writes of shared accounts are**:
/// fixed, 3 MiB, above what the tables take at their most, 4,096 entries
/// each: the list of the publishes that wait (48 bytes an entry, 192
/// KiB), that of the places of the transactions seen (24 bytes, 96 KiB),
/// that of the refused writes (40 bytes, 160 KiB), that of the
/// writers told (48 bytes, 192 KiB), that of the writes of shared
/// accounts (24 bytes, 96 KiB), and the map of the signatures that wait, whose buckets a churn
/// of signatures grows to four times its entries at most (16,384
/// buckets of 17 bytes, 272 KiB), the count of the writers told (16,384
/// buckets of 33 bytes, 528 KiB), and the marks of the refused writes and
/// of the writers let go, 4,096 addresses each (16,384 buckets of 41
/// bytes at most, 656 KiB each). Counted at what the tables' room
/// takes, as their capacities say.
pub const BEFORE_WAITS: PartSpec = PartSpec {
    name: "index.before.waits",
    tier: Tier::Fixed,
    bound: Bytes::Bytes(3 << 20),
};

/// **How many slots a state before is kept**: a fill is looked at a few
/// slots after its own.
pub const BEFORE_SLOTS: u64 = 150;

/// What a kept state is counted at beside its accounts' bytes.
pub const KEPT_BYTES: u64 = (size_of::<Kept>() + 64) as u64;

/// A boundary's slot, and the first bytes of its transaction's
/// signature where its writes named one.
///
/// Eight bytes: two transactions of one slot whose signatures share
/// them are told apart by their places where the feed told those
/// (`other_writer`), and taken as one where it told neither. By chance
/// two given transactions share them once in 2^64; on purpose a pair
/// takes some 2^32 signings, both must land on the pool in one slot,
/// and all it gains is a false self-check of that fill.
pub(crate) type Moment = (u64, Option<[u8; 8]>);

/// **Why there is no state before a fill.** A closed list, with fixed
/// labels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoBefore {
    /// Nothing is kept of the pool's publish at the fill's transaction:
    /// the pool is not of those kept, its state was not published at that
    /// boundary, or what was kept was let go.
    NotKept,
    /// A publish of the pool in the slot of a boundary whose writes named
    /// no transaction.
    NoCause,
    /// Another transaction published the pool in the slot, or the state
    /// before was published in the slot, and neither the balances shown
    /// nor the transactions' places prove what the slot moved; or, on
    /// every path, a write of an account the state holds since the state
    /// before's slot was refused as older than one held, a transaction told as taking the
    /// pool writable since the state before's slot has no publish of it
    /// kept, or the feed told a hole ending past the state before's slot,
    /// or the state holds an account unverified at the fill's boundary;
    /// or two publishes of the slot named by the fill's signature bytes
    /// stand at two places, two transactions and not one; or a publish of
    /// an earlier slot was kept after the fill's first, a write of an
    /// earlier transaction come after the fill's was told.
    OtherWriter,
    /// An account the state reads live moved in the slot.
    LiveWritten,
    /// The state before was published at no transaction's boundary: a
    /// start, a read, a snapshot; or it holds an account written past the
    /// fill's slot, read from a node ahead of the feed.
    Unproven,
    /// The pool had no state before.
    First,
}

impl NoBefore {
    pub const ALL: [NoBefore; 6] = [
        NoBefore::NotKept,
        NoBefore::NoCause,
        NoBefore::OtherWriter,
        NoBefore::LiveWritten,
        NoBefore::Unproven,
        NoBefore::First,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            NoBefore::NotKept => "not_kept",
            NoBefore::NoCause => "no_cause",
            NoBefore::OtherWriter => "other_writer",
            NoBefore::LiveWritten => "live_written",
            NoBefore::Unproven => "unproven",
            NoBefore::First => "first",
        }
    }
}

/// One publish of a pool kept.
struct Kept {
    /// Which of its account's pairs it was published as.
    pair: u16,
    /// When it was published.
    at: Moment,
    /// Its transaction's place in the slot, where the transaction was
    /// seen: at its boundary, or once it came after.
    index: Option<u32>,
    /// Whether that place is the one the transaction was seen at before
    /// this boundary: the next it is told at, if any, takes its stead.
    recalled: bool,
    /// The state before it, and when that one was published.
    prev: Option<Arc<PoolState>>,
    prev_at: Option<Moment>,
    /// The accounts the state before reads live, as they were at this
    /// boundary, and the slots of their writes; one its pool reads as
    /// shared ([`Pool::shared`]) as it was before the boundary read it
    /// again, as the transaction found it.
    lives: Vec<(Address, Live)>,
    /// Those of them kept as the transaction found them, whose writes are
    /// remembered by slot and transaction ([`Shared::logged`]): the mints,
    /// which a pool that mints or burns moves at each of its own trades,
    /// and what its pool reads as shared.
    found: Vec<Address>,
    clock: Option<Clock>,
    /// The end of the latest hole in the feed the store knew of at this
    /// boundary ([`dad_store::Coverage::covered_since`]).
    covered: u64,
    /// How many holes it had been told ([`dad_store::Store::holes_told`]).
    holes: u64,
    /// The accounts of the state before the store held unverified at
    /// this boundary ([`dad_store::Store::unverified`]): written below the
    /// end of a hole whose repair had not read them again (a start's, after
    /// a snapshot), or at a slot the chain left.
    unverified: Vec<Address>,
    /// The accounts this publish moved from the state before: those whose
    /// bytes, owner or lamports changed, came or went. `None` where there
    /// was no state before.
    moved: Option<Vec<Address>>,
    bytes: u64,
}

/// A write of a shared account remembered: the first bytes of its
/// transaction's signature, where it named one, and the account's cell.
type SharedWrite = (Option<[u8; 8]>, u32);

/// A writer told, as [`Shelf::told`] counts it: its slot, the first bytes
/// of its signature, the first bytes of its pool.
type WriterTold = (u64, [u8; 8], [u8; 4]);

/// The entry of a writer told in [`Shelf::told`].
fn told(slot: u64, cause: [u8; 8], pool: &Address) -> WriterTold {
    let [a, b, c, d, ..] = pool.to_bytes();
    (slot, cause, [a, b, c, d])
}

/// One writer told less under `entry`.
fn untold(counts: &mut HashMap<WriterTold, u32>, entry: WriterTold) {
    if let Some(n) = counts.get_mut(&entry) {
        *n -= 1;
        if *n == 0 {
            counts.remove(&entry);
        }
    }
}

/// What is kept, by pool, and the order it came in.
#[derive(Default)]
struct Shelf {
    by_pool: HashMap<Address, VecDeque<Kept>>,
    order: VecDeque<(Address, u64)>,
    bytes: u64,
    /// The publishes kept whose transaction was not seen at their
    /// boundary, in the order they came: the slot, the first bytes of
    /// the signature, the pool; and by signature, the slot it last
    /// waited at.
    waiting: HashMap<[u8; 8], u64>,
    waiting_order: VecDeque<(u64, [u8; 8], Address)>,
    /// The places in their slots of the transactions seen, the oldest
    /// first: a transaction told before its writes, or between two
    /// boundaries of them, publishes nothing at its own, and the publishes
    /// after it are given its place from here.
    places: VecDeque<(u64, ([u8; 8], u32))>,
    /// The accounts whose write was refused as older than one held, by
    /// slot, the oldest first; and of those let go, the highest slot of
    /// each account.
    older: VecDeque<(u64, Address)>,
    older_lost: Lost,
    /// The transactions told as taking a kept pool's own account writable
    /// whose publish of it was not kept yet (let go once one is), by slot,
    /// the oldest first:
    /// the first bytes of the signature, the pool; and of those let go,
    /// the highest slot of each pool.
    writers: VecDeque<(u64, ([u8; 8], Address))>,
    /// How many of `writers` each slot, signature and start of a pool's
    /// address has: what a publish looks up, where the list is read only
    /// for one it holds. Many writers told are never published (an account
    /// taken writable and left as it was), so the list can stand full, and
    /// reading it whole at each publish held the writer.
    told: HashMap<WriterTold, u32>,
    writers_lost: Lost,
    /// The clock written for each recent slot, as the boundaries found
    /// it, the oldest first; and the highest slot of those let go.
    clocks: VecDeque<(u64, Clock)>,
    clocks_lost: u64,
    /// The writes of the accounts pools read as shared ([`Pool::shared`])
    /// that moved them, by slot, the oldest first: the first bytes of the
    /// transaction's signature, where the write named it, and the
    /// account's cell; and the highest slot of those let go, or up to
    /// which such an account's writes may never have come (forgotten and
    /// read again).
    shared: VecDeque<(u64, SharedWrite)>,
    shared_lost: u64,
    /// The entries of the tables and the bytes they take, as last
    /// counted in the ledger.
    waits: (u64, u64),
}

/// **The highest slot let go of each address a table remembers**: a pool
/// that trades once in an hour has a state before older than the table
/// goes back, and only what was let go of it says that state lacks a
/// write. Past [`WAITING`] addresses, the quarter let go at the lowest
/// slots goes, and any address may have had a write up to the highest of
/// them.
#[derive(Default)]
struct Lost {
    of: HashMap<Address, u64>,
    past: u64,
}

impl Lost {
    fn add(&mut self, key: Address, slot: u64) {
        if let Some(at) = self.of.get_mut(&key) {
            *at = (*at).max(slot);
            return;
        }
        if self.of.len() >= WAITING {
            let mut slots: Vec<u64> = self.of.values().copied().collect();
            let (_, low, _) = slots.select_nth_unstable(WAITING / 4);
            self.past = self.past.max(*low);
            let past = self.past;
            self.of.retain(|_, at| *at > past);
        }
        self.of.insert(key, slot);
    }

    /// Whether an entry of `key` at `slot` or past it was let go; or, of
    /// those no address is known of any more, one of any address at `any`
    /// or past it, which may be `key`'s.
    fn since(&self, key: &Address, slot: u64, any: u64) -> bool {
        self.past >= any || self.of.get(key).is_some_and(|at| *at >= slot)
    }
}

/// **How many slots a publish waits for its transaction**: a provider
/// tells a transaction a few writes after its accounts', in its slot.
pub const WAIT_SLOTS: u64 = 4;

/// **The most publishes that wait for their transaction**, and the most
/// refused writes and writers told remembered: past them the oldest go,
/// and a slot whose refusals or writers were let go proves no order.
/// Counted in [`BEFORE_WAITS`].
pub const WAITING: usize = 4_096;

/// **The states kept before each publish**, the index's: see the
/// [module](self).
pub(crate) struct Befores {
    /// One pool in `every` by its address is kept; 0: none.
    every: AtomicU32,
    held: Mutex<Shelf>,
    counted: Option<(Arc<Ledger>, PartId)>,
    /// Where the tables that wait are counted.
    waits_part: Option<PartId>,
    bound: u64,
    kept: AtomicU64,
    evicted: AtomicU64,
    /// The pools kept whose last publish the writer remembers
    /// ([`Keeping`]): one entry each, let go when the pool leaves.
    tracked: AtomicU64,
    /// The slots the chain left lately, as the store said them at a
    /// boundary: a state before that holds a write of one is not judged,
    /// read again since or not.
    left: Mutex<BTreeSet<u64>>,
    /// The publishes let go for room or age, and their bytes, to be
    /// dropped off the writer ([`Befores::let_go`]): the last reference to
    /// a state before is often the one kept, and dropping a state can cost
    /// more than building it. Past [`Befores::pile_most`] bytes the writer
    /// drops them itself.
    pile: Mutex<(Vec<Kept>, u64)>,
}

/// **What the states kept did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BeforeStats {
    /// Publishes kept now, and their bytes.
    pub held: u64,
    pub bytes: u64,
    /// Publishes kept since the start, and those let go for room or age.
    pub kept: u64,
    pub evicted: u64,
    /// The pools whose last publish the writer remembers, to tell the
    /// next one's state before: one entry each (a pool's number, a slot
    /// and the first bytes of a signature, about 32 bytes with the map's
    /// own), as many as the pools kept the index holds.
    pub tracked: u64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Befores {
    pub(crate) fn new(ledger: Option<&Arc<Ledger>>) -> Befores {
        let counted = ledger.and_then(|l| l.part(BEFORE.name).map(|p| (l.clone(), p)));
        let bound = match &counted {
            Some((l, p)) => l.bound(*p),
            None => match BEFORE.bound {
                Bytes::Bytes(b) => b,
                _ => 0,
            },
        };
        let waits_part = ledger.and_then(|l| l.part(BEFORE_WAITS.name));
        Befores {
            every: AtomicU32::new(0),
            held: Mutex::new(Shelf::default()),
            counted,
            waits_part,
            bound,
            kept: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
            tracked: AtomicU64::new(0),
            pile: Mutex::new((Vec::new(), 0)),
            left: Mutex::new(BTreeSet::new()),
        }
    }

    /// The most bytes of publishes let go that wait for a look to drop
    /// them: a sixteenth of the bound.
    fn pile_most(&self) -> u64 {
        self.bound / 16
    }

    /// **The store says `dead` are left** at the boundary of `head`: each
    /// remembered for [`BEFORE_SLOTS`] slots.
    pub(crate) fn left(&self, dead: &[u64], head: u64) {
        let mut left = lock(&self.left);
        left.extend(dead.iter().copied());
        let floor = head.saturating_sub(BEFORE_SLOTS);
        while left.first().is_some_and(|s| *s < floor) {
            left.pop_first();
        }
    }

    /// **Drops the publishes let go since the last call**, on the caller's
    /// thread: the self-check's, which looks the states before up, and not
    /// the writer's.
    pub(crate) fn let_go(&self) {
        let dead = {
            let mut pile = lock(&self.pile);
            let room = pile.0.capacity();
            pile.1 = 0;
            std::mem::replace(&mut pile.0, Vec::with_capacity(room))
        };
        drop(dead);
    }

    /// Whether the pool at `key` is of those kept.
    pub(crate) fn keeps(&self, key: &Address) -> bool {
        let every = self.every.load(Ordering::Relaxed);
        if every == 0 {
            return false;
        }
        let mut first = [0u8; 8];
        first.copy_from_slice(&key.as_ref()[..8]);
        u64::from_le_bytes(first) % u64::from(every) == 0
    }

    /// **A boundary found `clock`**: remembered as its slot's, where it is
    /// of a slot past the last remembered.
    pub(crate) fn clocked(&self, clock: Clock) {
        let mut held = lock(&self.held);
        if held
            .clocks
            .back()
            .is_some_and(|(slot, _)| *slot >= clock.slot)
        {
            return;
        }
        let Shelf {
            clocks,
            clocks_lost,
            ..
        } = &mut *held;
        remember(clocks, clock.slot, clock, |at, _| {
            *clocks_lost = (*clocks_lost).max(at)
        });
    }

    fn push(&self, pool: Address, mut kept: Kept, head: u64) {
        let bytes = kept.bytes;
        let mut held = lock(&self.held);
        let waits = kept.index.is_none();
        // Its transaction seen at an earlier boundary.
        if let (None, (slot, Some(cause))) = (kept.index, kept.at) {
            kept.index = (held.places.iter().rev())
                .take_while(|(at, _)| at.saturating_add(WAIT_SLOTS) >= slot)
                .find(|(at, (of, _))| (*at, *of) == (slot, cause))
                .map(|(_, (_, place))| *place);
            kept.recalled = kept.index.is_some();
        }
        let (mut gone, mut gone_bytes) = (0u32, 0u64);
        let mut dead: Vec<Kept> = Vec::new();
        // Past the bound or the slots kept, the oldest go first.
        while let Some(&(key, slot)) = held.order.front() {
            let old = head.saturating_sub(slot) > BEFORE_SLOTS;
            if !old && held.bytes + bytes <= self.bound {
                break;
            }
            held.order.pop_front();
            let mut emptied = false;
            let mut freed = 0;
            if let Some(list) = held.by_pool.get_mut(&key) {
                if let Some(k) = list.pop_front() {
                    gone += 1;
                    freed = k.bytes;
                    dead.push(k);
                }
                emptied = list.is_empty();
            }
            gone_bytes += freed;
            held.bytes -= freed.min(held.bytes);
            if emptied {
                held.by_pool.remove(&key);
            }
        }
        let slot = kept.at.0;
        while let Some(&(at, cause, _)) = held.waiting_order.front() {
            if at + WAIT_SLOTS >= slot && held.waiting_order.len() < WAITING {
                break;
            }
            held.waiting_order.pop_front();
            if held.waiting.get(&cause) == Some(&at) {
                held.waiting.remove(&cause);
            }
        }
        if let (true, Some(cause)) = (waits, kept.at.1) {
            held.waiting.insert(cause, slot);
            held.waiting_order.push_back((slot, cause, pool));
        }
        // A writer told of this publish's transaction is matched by it: let
        // go now, not at its age, so the writers of a provider that tells
        // transactions before their writes do not fill the table.
        if let Some(cause) = kept.at.1 {
            let entry = told(slot, cause, &pool);
            if held.told.contains_key(&entry) {
                let Shelf {
                    writers,
                    told: counts,
                    ..
                } = &mut *held;
                writers.retain(|(at, (c, p))| {
                    let published = (*at, *c, *p) == (slot, cause, pool);
                    if published {
                        untold(counts, entry);
                    }
                    !published
                });
            }
        }
        held.order.push_back((pool, slot));
        held.by_pool.entry(pool).or_default().push_back(kept);
        held.bytes += bytes;
        self.count_waits(&mut held);
        drop(held);
        // What was let go is dropped by the next look, not here, while
        // the pile holds it.
        if !dead.is_empty() {
            let mut pile = lock(&self.pile);
            if pile.1.saturating_add(gone_bytes) <= self.pile_most() {
                pile.0.append(&mut dead);
                pile.1 += gone_bytes;
            }
        }
        drop(dead);
        self.kept.fetch_add(1, Ordering::Relaxed);
        if gone > 0 {
            self.evicted.fetch_add(u64::from(gone), Ordering::Relaxed);
        }
        if let Some((ledger, part)) = &self.counted {
            if gone > 0 {
                ledger.evicted(*part, gone, gone_bytes);
            }
            ledger.charge(*part, 1, bytes);
        }
    }

    /// **The transaction `cause` at `slot` is at `place` in it**: the
    /// publishes kept at an earlier boundary of it in that slot, which
    /// wait, are given that place, and those of a later one find it
    /// remembered.
    fn indexed(&self, slot: u64, cause: [u8; 8], place: u32) {
        if self.every.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut held = lock(&self.held);
        remember(&mut held.places, slot, (cause, place), |_, _| {});
        if held.waiting.remove(&cause).is_none() {
            self.count_waits(&mut held);
            return;
        }
        let Shelf {
            by_pool,
            waiting_order,
            ..
        } = &mut *held;
        for (_, _, pool) in waiting_order.iter().filter(|(_, c, _)| *c == cause) {
            if let Some(list) = by_pool.get_mut(pool) {
                for k in list.iter_mut().rev() {
                    if k.at == (slot, Some(cause)) && (k.index.is_none() || k.recalled) {
                        k.index = Some(place);
                        k.recalled = false;
                    }
                }
            }
        }
    }

    /// A write of `key` at `slot` refused as older than one held.
    fn older(&self, slot: u64, key: Address) {
        if self.every.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut held = lock(&self.held);
        let Shelf {
            older, older_lost, ..
        } = &mut *held;
        remember(older, slot, key, |at, key| older_lost.add(key, at));
        self.count_waits(&mut held);
    }

    /// **A write at `slot` of the transaction `cause` moved the account of
    /// the cell `cell`**, which a pool reads as shared: a fill of the slot
    /// by another transaction is not judged on the copy kept before it.
    pub(crate) fn shared_wrote(&self, slot: u64, cause: Option<[u8; 8]>, cell: u32) {
        if self.every.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut held = lock(&self.held);
        let Shelf {
            shared,
            shared_lost,
            ..
        } = &mut *held;
        remember(shared, slot, (cause, cell), |at, _| {
            *shared_lost = (*shared_lost).max(at)
        });
        self.count_waits(&mut held);
    }

    /// **A write of an account a pool reads as shared, up to `slot`, may
    /// never have come**: it was forgotten and read again at `slot`.
    pub(crate) fn lose_shared(&self, slot: u64) {
        if self.every.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut held = lock(&self.held);
        held.shared_lost = held.shared_lost.max(slot);
    }

    /// **The transaction `cause` in `slot` was told as one that may write
    /// the account of `pool`, a kept pool**: remembered where no publish of
    /// the pool at a boundary of it is kept yet, for the slot's order to be
    /// proven only once one is.
    fn wrote(&self, slot: u64, cause: [u8; 8], pool: Address) {
        if self.every.load(Ordering::Relaxed) == 0 {
            return;
        }
        let mut held = lock(&self.held);
        let published = held
            .by_pool
            .get(&pool)
            .is_some_and(|list| list.iter().rev().any(|k| k.at == (slot, Some(cause))));
        if published {
            return;
        }
        let Shelf {
            writers,
            told: counts,
            writers_lost,
            ..
        } = &mut *held;
        *counts.entry(told(slot, cause, &pool)).or_default() += 1;
        remember(writers, slot, (cause, pool), |at, (cause, pool)| {
            untold(counts, told(at, cause, &pool));
            writers_lost.add(pool, at)
        });
        self.count_waits(&mut held);
    }

    /// **What the tables that wait hold, told the ledger**: their
    /// entries, and the bytes they take ([`waits_bytes`]), as they moved
    /// since it was last told.
    fn count_waits(&self, held: &mut Shelf) {
        let entries = (held.waiting_order.len()
            + held.places.len()
            + held.older.len()
            + held.writers.len()
            + held.shared.len()) as u64;
        let now = (entries, waits_bytes(held));
        let was = std::mem::replace(&mut held.waits, now);
        let (Some((ledger, _)), Some(part)) = (&self.counted, self.waits_part) else {
            return;
        };
        let n = |d: u64| u32::try_from(d).unwrap_or(u32::MAX);
        if now.0 > was.0 || now.1 > was.1 {
            let more = (now.0.saturating_sub(was.0), now.1.saturating_sub(was.1));
            ledger.charge(part, n(more.0), more.1);
        }
        if was.0 > now.0 || was.1 > now.1 {
            let less = (was.0.saturating_sub(now.0), was.1.saturating_sub(now.1));
            ledger.credit(part, n(less.0), less.1);
        }
    }

    pub(crate) fn stats(&self) -> BeforeStats {
        let held = lock(&self.held);
        BeforeStats {
            held: held.order.len() as u64,
            bytes: held.bytes,
            kept: self.kept.load(Ordering::Relaxed),
            evicted: self.evicted.load(Ordering::Relaxed),
            tracked: self.tracked.load(Ordering::Relaxed),
        }
    }
}

/// **The bytes the tables that wait take**, as their capacities say: each
/// list its room at its entries' size; each map its buckets (a power of
/// two, 8/7 of its room or more) at an entry and a control byte each, and
/// a group of control bytes beside.
fn waits_bytes(held: &Shelf) -> u64 {
    use std::mem::size_of;
    let map = |room: usize, entry: usize| match room {
        0 => 0,
        _ => (room * 8 / 7).next_power_of_two() * (entry + 1) + 16,
    };
    let marks = size_of::<(Address, u64)>();
    let maps = map(held.waiting.capacity(), size_of::<([u8; 8], u64)>())
        + map(held.told.capacity(), size_of::<(WriterTold, u32)>())
        + map(held.older_lost.of.capacity(), marks)
        + map(held.writers_lost.of.capacity(), marks);
    let lists = held.waiting_order.capacity() * size_of::<(u64, [u8; 8], Address)>()
        + held.places.capacity() * size_of::<(u64, ([u8; 8], u32))>()
        + held.clocks.capacity() * size_of::<(u64, Clock)>()
        + held.older.capacity() * size_of::<(u64, Address)>()
        + held.writers.capacity() * size_of::<(u64, ([u8; 8], Address))>()
        + held.shared.capacity() * size_of::<(u64, SharedWrite)>();
    (lists + maps) as u64
}

/// **`entry` of `slot` remembered in `table`**: past [`WAITING`] entries
/// or [`BEFORE_SLOTS`] slots the oldest go, `lost` told each with its slot.
fn remember<T>(table: &mut VecDeque<(u64, T)>, slot: u64, entry: T, mut lost: impl FnMut(u64, T)) {
    while table.len() >= WAITING
        || table
            .front()
            .is_some_and(|(at, _)| at + BEFORE_SLOTS < slot)
    {
        let Some((at, gone)) = table.pop_front() else {
            break;
        };
        lost(at, gone);
    }
    table.push_back((slot, entry));
}

/// **The writer's side**: the moment of the boundary under way, and when
/// each pool kept was last published.
#[derive(Default)]
pub(crate) struct Keeping {
    moment: Option<Moment>,
    /// The place in its slot of the transaction under way, where it was
    /// seen at this boundary.
    index: Option<u32>,
    last: HashMap<PoolId, Moment>,
    /// The writers of kept pools the boundary under way's transactions
    /// were told as, handed to the index once the boundary is over and its
    /// publishes are kept ([`Keeping::told`]).
    wrote: Vec<(u64, [u8; 8], Address)>,
}

impl Keeping {
    /// A write or a transaction at `slot`, of the transaction `cause`:
    /// the moment of the boundary under way. **Of a second transaction**
    /// (the boundary between them passed over, the writer late) the moment
    /// names none until the boundary is over: what it publishes is what they
    /// all left, and the state before is what the first found.
    pub(crate) fn saw(&mut self, slot: u64, cause: Option<[u8; 8]>) {
        let one = self.moment.is_none_or(|(_, was)| was == cause);
        if self.moment != Some((slot, cause)) {
            self.index = None;
        }
        self.moment = Some((slot, cause.filter(|_| one)));
    }

    /// **The transaction `cause` at `slot`, at `index` in it**: the
    /// moment of the boundary under way, and the place of the publishes
    /// of an earlier boundary of it that wait.
    pub(crate) fn saw_tx(&mut self, index: &Index, slot: u64, cause: [u8; 8], at: u32) {
        self.saw(slot, Some(cause));
        if self.moment == Some((slot, Some(cause))) {
            self.index = Some(at);
        }
        index.befores.indexed(slot, cause, at);
    }

    /// **A write of `key` at `slot` refused as older than one held**:
    /// what the slot's publishes came in is not the chain's order.
    pub(crate) fn older(&self, index: &Index, slot: u64, key: Address) {
        index.befores.older(slot, key);
    }

    /// **The transaction `cause` in `slot`, which did not fail, was told
    /// as one that may write the account of the kept pool `pool`**: the slot's
    /// order is proven only where a publish of it is kept. Held until the
    /// boundary is over: a look in between, on another thread, would find a
    /// writer whose publish the boundary is about to keep, and refuse a
    /// fill before it (`other_writer`).
    pub(crate) fn wrote(&mut self, slot: u64, cause: [u8; 8], pool: Address) {
        self.wrote.push((slot, cause, pool));
    }

    /// **The boundary is over**: its publishes kept, the writers it was
    /// told of are handed to the index, each remembered where no publish of
    /// it is kept.
    pub(crate) fn told(&mut self, index: &Index) {
        for (slot, cause, pool) in self.wrote.drain(..) {
            index.befores.wrote(slot, cause, pool);
        }
        self.moment = None;
        self.index = None;
    }

    /// The pool `id` left: nothing of its publishes is the next one's.
    pub(crate) fn left(&mut self, index: &Index, id: PoolId) {
        if self.last.remove(&id).is_some() {
            index
                .befores
                .tracked
                .store(self.last.len() as u64, Ordering::Relaxed);
        }
    }

    /// **The pool `id` at `key` was published** at this boundary as
    /// `new`, `prev` the state it replaced: kept where the pool is. What it
    /// is counted at is what it alone holds: an account of `prev` that
    /// shares its data allocation with `new` is counted by its address.
    #[expect(clippy::too_many_arguments, reason = "one publish, from its parts")]
    pub(crate) fn published(
        &mut self,
        index: &Index,
        store: &Store,
        shared: &Shared,
        id: PoolId,
        (key, pair): (Address, u16),
        prev: Option<Arc<PoolState>>,
        new: &PoolState,
    ) {
        if !index.befores.keeps(&key) {
            return;
        }
        let at = self.moment.unwrap_or((store.head(), None));
        let prev_at = self.last.insert(id, at);
        if prev_at.is_none() {
            index
                .befores
                .tracked
                .store(self.last.len() as u64, Ordering::Relaxed);
        }
        let mut bytes = KEPT_BYTES;
        let mut lives = Vec::new();
        let mut unverified = Vec::new();
        let mut found = Vec::new();
        let moved = prev.as_deref().map(|prev| moved(prev, new));
        bytes += 32 * moved.as_ref().map_or(0, |m| m.len() as u64);
        if let Some(prev) = &prev {
            for bound in prev.bound.iter() {
                match &bound.bind {
                    Bind::Own(account) => {
                        let shared = new.bound(&bound.key).is_some_and(|b| {
                            matches!(&b.bind, Bind::Own(a) if Arc::ptr_eq(&a.data, &account.data))
                        });
                        bytes += 32 + if shared { 0 } else { account.data.len() as u64 };
                    }
                    Bind::Live(cell) => {
                        // One read as the transaction found it: the
                        // boundary read it again before.
                        let logged = shared.logged(*cell);
                        if logged {
                            found.push(bound.key);
                        }
                        let before = logged.then(|| shared.before(*cell));
                        let live = before.flatten().unwrap_or_else(|| index.reads.live(*cell));
                        if let Held::Present(account) = &live.held {
                            bytes += 72 + account.data.len() as u64;
                        }
                        if store.unverified(live.slot) {
                            unverified.push(bound.key);
                        }
                        lives.push((bound.key, live));
                        continue;
                    }
                    Bind::Absent | Bind::NotHeld => bytes += 32,
                }
                if !matches!(bound.bind, Bind::NotHeld) && store.unverified(bound.slot.get()) {
                    unverified.push(bound.key);
                }
            }
        }
        bytes += 32 * (unverified.len() + found.len()) as u64;
        let kept = Kept {
            pair,
            at,
            index: self.index,
            recalled: false,
            prev,
            prev_at,
            lives,
            found,
            clock: store.clock(),
            covered: store.coverage().covered_since,
            holes: store.holes_told(),
            unverified,
            moved,
            bytes,
        };
        index.befores.push(key, kept, store.head());
    }
}

/// **The pair of the account a transaction traded**, where `list` holds
/// the publishes of several: the one pair whose two mints are of `traded`,
/// what the pool's own swaps moved. Where that says none or more than one:
/// the one whose two mints moved, as `shown` says it, in accounts its
/// states hold; else, as where a side is minted or burnt, the one pair of
/// whose two mints the transaction shows an account; the first where none
/// or more than one is.
fn pair_shown(list: &VecDeque<Kept>, slot: u64, shown: &[BalanceWrite], traded: &[Address]) -> u16 {
    if list.iter().all(|k| k.pair == 0) {
        return 0;
    }
    // The one pair `has` both mints of.
    let one = |has: &dyn Fn(&Address) -> bool| {
        let mut named = (list.iter())
            .filter(|k| k.at.0 == slot)
            .filter_map(|k| Some((k.pair, k.prev.as_ref()?.pool.pair())))
            .filter(|(_, pair)| has(&pair.base.mint) && has(&pair.quote.mint))
            .map(|(pair, _)| pair);
        let first = named.next()?;
        named.all(|other| other == first).then_some(first)
    };
    if let Some(pair) = one(&|mint| traded.contains(mint)) {
        return pair;
    }
    let of = |k: &&Kept| {
        let Some(prev) = k.prev.as_ref().filter(|_| k.at.0 == slot) else {
            return false;
        };
        let pair = prev.pool.pair();
        [pair.base.mint, pair.quote.mint].iter().all(|mint| {
            shown.iter().any(|b| {
                b.mint == *mint
                    && b.slot == slot
                    && b.before.is_some_and(|before| before != b.amount)
                    && prev.bound(&b.account).is_some()
            })
        })
    };
    if let Some(k) = list.iter().find(of) {
        return k.pair;
    }
    one(&|mint| shown.iter().any(|b| b.mint == *mint && b.slot == slot)).unwrap_or(0)
}

/// **The accounts `new` moved from `prev`**: those of either list whose
/// binding differs. One held by value is compared by bytes and not by
/// reference (a write of the same bytes moves nothing); one read live by
/// its cell alone, as a write changes the cell and not the list: its
/// writes are judged in [`Index::before_shown`].
fn moved(prev: &PoolState, new: &PoolState) -> Vec<Address> {
    moved_of(&prev.bound, &new.bound)
}

/// [`moved`] on the two lists, each sorted by address.
fn moved_of(prev: &[Bound], new: &[Bound]) -> Vec<Address> {
    let at = |list: &'_ [Bound], key: &Address| list.binary_search_by(|b| b.key.cmp(key)).ok();
    let same = |a: &Bind, b: &Bind| match (a, b) {
        (Bind::Own(a), Bind::Own(b)) => a == b,
        (Bind::Live(a), Bind::Live(b)) => a == b,
        (Bind::Absent, Bind::Absent) | (Bind::NotHeld, Bind::NotHeld) => true,
        _ => false,
    };
    let mut out: Vec<Address> = new
        .iter()
        .filter(|b| !at(prev, &b.key).is_some_and(|p| same(&prev[p].bind, &b.bind)))
        .map(|b| b.key)
        .collect();
    out.extend(
        prev.iter()
            .filter(|p| at(new, &p.key).is_none())
            .map(|p| p.key),
    );
    out
}

/// The Token-2022 extensions of a token account that no transfer moves:
/// immutable owner, memo transfer, CPI guard, transfer hook account (its
/// flag is set only within a transfer), pausable account.
const STILL_EXTENSIONS: [u16; 5] = [7, 8, 11, 15, 27];

/// **`account` with its amount the balance `shown` says it had before**,
/// where `shown` is that account's (its mint, its owner, its token
/// program) and the amount is all a transfer moves of it: a token
/// account of either program whose extensions, where it has any, are of
/// [`STILL_EXTENSIONS`]. `None` otherwise.
fn shown_as(account: &Account, shown: &BalanceWrite) -> Option<Account> {
    let before = shown.before?;
    let read = dad_token::account::decode(&account.data, &account.owner)?;
    if account.owner != shown.token_program || read.mint != shown.mint || read.owner != shown.wallet
    {
        return None;
    }
    let len = dad_token::account::TOKEN_ACCOUNT_LEN;
    if account.data.len() > len {
        if account.owner != TOKEN_2022_PROGRAM {
            return None;
        }
        // The account type's byte, then each extension's type, length and
        // value; zeros to the end are no extension.
        let mut rest = account.data.get(len + 1..)?;
        while rest.len() >= 2 {
            let kind = u16::from_le_bytes([rest[0], rest[1]]);
            if kind == 0 {
                break;
            }
            let size = usize::from(u16::from_le_bytes(rest.get(2..4)?.try_into().ok()?));
            if !STILL_EXTENSIONS.contains(&kind) {
                return None;
            }
            rest = rest.get(4 + size..)?;
        }
    } else if account.owner != TOKEN_PROGRAM && account.owner != TOKEN_2022_PROGRAM {
        return None;
    }
    let mut data = account.data.to_vec();
    data.get_mut(64..72)?.copy_from_slice(&before.to_le_bytes());
    Some(Account {
        data: Arc::from(data),
        ..account.clone()
    })
}

/// **The state a transaction found on a pool**, as the index published it
/// before the transaction's boundary ([`Index::before`]). It reads as its
/// module reads a state; a key outside its list is not held, and said
/// ([`Before::read_outside`]).
pub struct Before {
    state: Arc<PoolState>,
    /// The pool's vaults as the transaction's balances before show them,
    /// where they stand for the state's ([`Index::before_shown`]).
    shown: Vec<(Address, Account)>,
    /// The slot of the boundary the state was published at, or the
    /// earlier one the slot's chain of publishes started on.
    published: u64,
    holes: u64,
    lives: Vec<(Address, Live)>,
    clock: Option<Clock>,
    outside: AtomicBool,
}

impl Before {
    /// The pool, as its module opened it then.
    pub fn pool(&self) -> &dyn Pool {
        &*self.state.pool
    }

    /// The pool's place in the registry.
    pub fn venue(&self) -> VenueIx {
        self.state.venue
    }

    /// Every account the state reads, as [`crate::IndexPin::keys`] says
    /// them, and its pair's two mints.
    pub fn reads(&self) -> impl Iterator<Item = Address> + '_ {
        let pair = self.state.pool.pair();
        let mints = [pair.base.mint, pair.quote.mint];
        self.state.bound.iter().map(|b| b.key).chain(mints)
    }

    /// The oldest slot of the accounts that move, as the state was
    /// published.
    pub fn state_slot(&self) -> u64 {
        self.state.state_slot.get()
    }

    /// **How many holes in the feed the store had been told of at the
    /// fill's boundary**: the state may lack a write one told since lost
    /// ([`dad_store::Store::lost_since`]).
    pub fn holes(&self) -> u64 {
        self.holes
    }

    /// **Every account the state reads, and the slot it was written at**:
    /// the vaults the transaction's balances show aside, which are as it
    /// found them. What each held is [`Accounts::get`]'s.
    pub fn written(&self) -> impl Iterator<Item = (Address, u64)> + '_ {
        let own = |b: &&Bound| matches!(b.bind, Bind::Own(_) | Bind::Absent);
        let own = (self.state.bound.iter().filter(own)).map(|b| (b.key, b.slot.get()));
        let lives = self.lives.iter().map(|(k, live)| (*k, live.slot));
        own.chain(lives)
            .filter(|(k, _)| !self.shown.iter().any(|(v, _)| v == k))
    }

    /// **The slot the account of the state written longest ago was written
    /// at** ([`Before::written`]).
    pub fn oldest(&self) -> u64 {
        let slots = self.written().map(|(_, slot)| slot);
        slots.min().unwrap_or(self.published)
    }

    /// **The slot of the boundary the state was published at**, or,
    /// where an earlier publish of the fill's slot is the state before,
    /// the slot the slot's chain of publishes started on (the state holds
    /// what that slot's publish held of every account the slot's trades
    /// did not write): what the caller holds to the chain's own (an
    /// ancestor of the fill's slot, not a fork it left).
    pub fn published(&self) -> u64 {
        self.published
    }

    /// The chain's clock of the transaction's slot, where the index found
    /// it at a boundary since; else as the index held it at the
    /// transaction's boundary; none where that one is of a later slot.
    pub fn clock(&self) -> Option<Clock> {
        self.clock
    }

    /// **Whether a read fell outside the state's list** since it was
    /// given: what was answered for it is not held, as nothing proves what
    /// it was.
    pub fn read_outside(&self) -> bool {
        self.outside.load(Ordering::Relaxed)
    }

    /// The program that owns the account at `key`, where the state's list
    /// has it and it is there. A key outside the list is no read of it.
    pub fn owner_of(&self, key: &Address) -> Option<Address> {
        self.state.bound(key)?;
        match self.get(key) {
            Held::Present(account) => Some(account.owner),
            _ => None,
        }
    }
}

impl Accounts for Before {
    fn get(&self, key: &Address) -> Held {
        if let Some((_, account)) = self.shown.iter().find(|(k, _)| k == key) {
            return Held::Present(account.clone());
        }
        if let Some((_, live)) = self.lives.iter().find(|(k, _)| k == key) {
            return live.held.clone();
        }
        match self.state.bound(key) {
            Some(bound) => match &bound.bind {
                Bind::Own(account) => Held::Present(account.clone()),
                Bind::Absent => Held::Absent,
                Bind::NotHeld | Bind::Live(_) => Held::NotHeld,
            },
            None => {
                self.outside.store(true, Ordering::Relaxed);
                Held::NotHeld
            }
        }
    }
}

impl Index {
    /// **Keeps the state before each publish** of one pool in `every`, by
    /// a hash of its address; 0 keeps none, as an index does until told.
    pub fn keep_befores(&self, every: u32) {
        self.befores.every.store(every, Ordering::Relaxed);
    }

    /// Whether the pool at `key` is of those whose states before are
    /// kept.
    pub fn keeps_before(&self, key: &Address) -> bool {
        self.befores.keeps(key)
    }

    /// What the states kept did.
    pub fn befores(&self) -> BeforeStats {
        self.befores.stats()
    }

    /// **The state the transaction of `signature` (its first eight bytes)
    /// found on the pool at `pool`**, at `slot`: the state published before
    /// the one of that transaction's boundary, and only where it is proven:
    /// the state before was published at a transaction's boundary in an
    /// earlier slot, and no other transaction published the pool in the
    /// slot, or the transactions' places in the slot prove its order
    /// ([`Index::before_shown`]); no write of an account it holds refused
    /// as older since the state before's slot, no transaction told as taking the pool
    /// writable since the state before's slot whose publish was not kept,
    /// no hole in the feed ending past that slot, as known at the
    /// boundary or at the look; and no account it reads live was written
    /// in the slot or since, or is not held at the look. Else why not
    /// ([`NoBefore`]).
    pub fn before(
        &self,
        pool: &Address,
        slot: u64,
        signature: [u8; 8],
    ) -> Result<Before, NoBefore> {
        self.before_shown(pool, slot, signature, &[], &[], &|_, _| None)
    }

    /// **[`Index::before`], or the transaction's own balances before** as
    /// the proof of its pool's vaults where other writers of the slot leave
    /// the order within it the only one: `shown`, the transaction's
    /// balances; `traded`, the mints the pool's own swaps moved, which say
    /// the pair of a pool that trades several ([`Before::pool`] is the pool
    /// of that pair), empty where they are not known; `vaults`, the two
    /// vaults of a pair of the pool as its module names them on the pool's
    /// account (the caller's, which may guard the module's code). Given
    /// where every publish of the pool in the slot was kept, named by its
    /// transaction, and moved nothing but those two vaults,
    /// the first published on a state of an earlier slot; where both
    /// vaults read in the state before and each balance shown is that
    /// account's and all a transfer moves of it; and where no other
    /// account the state reads live was written in the slot or since.
    pub fn before_shown(
        &self,
        pool: &Address,
        slot: u64,
        signature: [u8; 8],
        shown: &[BalanceWrite],
        traded: &[Address],
        vaults: &dyn Fn(&Account, u16) -> Option<[Address; 2]>,
    ) -> Result<Before, NoBefore> {
        self.befores.let_go();
        let held = lock(&self.befores.held);
        let every = held.by_pool.get(pool).ok_or(NoBefore::NotKept)?;
        let pair = pair_shown(every, slot, shown, traded);
        let list: Vec<&Kept> = every.iter().filter(|k| k.pair == pair).collect();
        let mut found: Option<&Kept> = None;
        let (mut no_cause, mut others, mut twins) = (false, false, false);
        for kept in list.iter().filter(|k| k.at.0 == slot) {
            match kept.at.1 {
                Some(cause) if cause == signature => {
                    // Two places in the slot: two transactions whose
                    // signatures share the bytes kept, not one.
                    let first = *found.get_or_insert(kept);
                    twins |= matches!((first.index, kept.index), (Some(a), Some(b)) if a != b);
                }
                Some(_) => others = true,
                None => no_cause = true,
            }
        }
        // The vaults as the transaction shows them, where another writer
        // of the slot leaves them no other proof.
        let replaced = || -> Option<Vec<(Address, Account)>> {
            let kept = found?;
            let prev = kept.prev.as_ref()?;
            if no_cause || !matches!(kept.prev_at, Some((_, Some(_)))) {
                return None;
            }
            let Some(Bind::Own(own)) = prev.bound(pool).map(|b| &b.bind) else {
                return None;
            };
            let named = vaults(own, pair)?;
            // The slot's first publish was on a state of an earlier one:
            // none of the slot's was let go before it.
            let first = list.iter().find(|k| k.at.0 == slot)?;
            if !matches!(first.prev_at, Some((at, Some(_))) if at < slot) {
                return None;
            }
            let only_vaults = |k: &&Kept| {
                k.moved
                    .as_ref()
                    .is_some_and(|m| m.iter().all(|a| named.contains(a)))
            };
            if !list.iter().filter(|k| k.at.0 == slot).all(only_vaults) {
                return None;
            }
            named
                .iter()
                .map(|vault| {
                    let account = match &prev.bound(vault)?.bind {
                        Bind::Own(account) => account.clone(),
                        Bind::Live(_) => {
                            match &kept.lives.iter().find(|(k, _)| k == vault)?.1.held {
                                Held::Present(account) => account.clone(),
                                _ => return None,
                            }
                        }
                        Bind::Absent | Bind::NotHeld => return None,
                    };
                    let balance = shown
                        .iter()
                        .find(|b| b.account == *vault && b.slot == slot)?;
                    Some((*vault, shown_as(&account, balance)?))
                })
                .collect()
        };
        // The order within the slot, proven by the places of the
        // transactions in it: the state before as it was published.
        let ordered = || -> Option<()> {
            let kept = found?;
            let prev = kept.prev.as_ref()?;
            let mut last: Option<&Kept> = None;
            for k in list.iter().filter(|k| k.at.0 == slot) {
                let index = k.index?;
                k.at.1?;
                // Each on the one before it, at a later place, or at the same
                // place of the same transaction: two boundaries of it one
                // after the other (its writes, then the transaction told
                // with its balances, which publish the pool again).
                let chained = match last {
                    None => matches!(k.prev_at, Some((at, Some(_))) if at < slot),
                    Some(l) => {
                        k.prev_at == Some(l.at)
                            && (l.index.is_some_and(|i| i < index)
                                || (l.at == k.at && l.index == Some(index)))
                    }
                };
                if !chained {
                    return None;
                }
                last = Some(k);
            }
            // Where the module names the vaults, the transaction's own
            // balances before are the state before's.
            let Some(Bind::Own(own)) = prev.bound(pool).map(|b| &b.bind) else {
                return None;
            };
            let Some(named) = vaults(own, pair) else {
                return Some(());
            };
            for vault in named {
                let Bind::Own(account) = &prev.bound(&vault)?.bind else {
                    return None;
                };
                let b = shown
                    .iter()
                    .find(|b| b.account == vault && b.slot == slot)?;
                let read = dad_token::account::decode(&account.data, &account.owner)?;
                let same = account.owner == b.token_program
                    && read.mint == b.mint
                    && read.owner == b.wallet
                    && b.before == Some(read.amount)
                    && Some(b.tx_index) == kept.index;
                if !same {
                    return None;
                }
            }
            Some(())
        };
        let mut shown_vaults = Vec::new();
        let mut in_order = false;
        if others {
            match replaced() {
                Some(v) => shown_vaults = v,
                None => {
                    ordered().ok_or(NoBefore::OtherWriter)?;
                    in_order = true;
                }
            }
        }
        if no_cause {
            return Err(NoBefore::NoCause);
        }
        if twins {
            return Err(NoBefore::OtherWriter);
        }
        let kept = found.ok_or(NoBefore::NotKept)?;
        // A publish of an earlier slot kept after the fill's first: a write
        // of a transaction before the fill's came after the fill's
        // transaction was told (its balances published the pool at that
        // boundary), so the state the fill's first publish replaced lacks
        // it, and no write was refused to say so.
        let mut after = list.iter().skip_while(|k| !std::ptr::eq(**k, kept)).skip(1);
        if after.any(|k| k.at.0 < slot) {
            return Err(NoBefore::OtherWriter);
        }
        let state = kept.prev.clone().ok_or(NoBefore::First)?;
        // An account the state holds, or one it reads live, written at a
        // slot the chain left: a fork's write, there until the fork was
        // seen, and what the fill found on the fork the chain took is not
        // known.
        {
            let left = lock(&self.befores.left);
            let of_left = |slot: &u64| left.contains(slot);
            let held = state
                .bound
                .iter()
                .any(|b| matches!(b.bind, Bind::Own(_) | Bind::Absent) && of_left(&b.slot.get()));
            if held || kept.lives.iter().any(|(_, live)| of_left(&live.slot)) {
                return Err(NoBefore::OtherWriter);
            }
        }
        // An account the state holds written past the fill's slot: read
        // from a node ahead of the feed, and published at a transaction's
        // boundary of a slot the writer had not left. The state is of a
        // later moment than the one the fill found.
        let ahead =
            |b: &Bound| matches!(b.bind, Bind::Own(_) | Bind::Absent) && b.slot.get() > slot;
        if state.bound.iter().any(ahead) {
            return Err(NoBefore::Unproven);
        }
        match kept.prev_at {
            None | Some((_, None)) => return Err(NoBefore::Unproven),
            Some((at, Some(_))) if at >= slot && shown_vaults.is_empty() && !in_order => {
                match replaced() {
                    Some(v) => shown_vaults = v,
                    None => ordered().ok_or(NoBefore::OtherWriter)?,
                }
            }
            Some(_) => {}
        }
        // The slot the chain of the slot's publishes started on, where an
        // earlier publish of the slot is the state before: the caller
        // holds it to the chain's own, as the state holds what that slot's
        // publish held of every account the slot's trades did not write.
        let root = list
            .iter()
            .find(|k| k.at.0 == slot)
            .and_then(|k| k.prev_at)
            .map_or(u64::MAX, |(at, _)| at);
        let published = kept.prev_at.map_or(0, |(at, _)| at).min(root);
        // A hole in the feed since: what it lost may be a write of any
        // account the state holds, between two trades of the slot or
        // before the first, and no chain of publishes shows it. Read as
        // the fill's boundary knew it and as the index knows it at the
        // look: a hole told after the boundary (a queue cut, a session
        // lost) can start below the fill's slot.
        let covered = kept
            .covered
            .max(self.reads.covered_since.load(Ordering::Acquire));
        if covered > published {
            return Err(NoBefore::OtherWriter);
        }
        // No write of an account the state holds refused as older than
        // one held, from the slot the state before was published at to the
        // fill's, on every path (a transfer into a vault that names no
        // program followed, before the trade in the chain; the last trade
        // of the slot before, come after the fill's own write): what the
        // publishes came in is not the chain's order, and the state before
        // lacks a write the chain made before the fill. The vaults the
        // balances shown prove aside. An account the pool reads as shared
        // is read as the copy the fill found, not as the state held it: a
        // write refused at a slot before the copy's own is one the copy
        // came after.
        let from = |key: &Address| {
            let copy = || kept.lives.iter().find(|(k, _)| k == key);
            match kept.found.contains(key) {
                true => copy().map_or(published, |(_, live)| live.slot),
                false => published,
            }
        };
        let reads = |key: &Address| {
            (key == pool || state.bound(key).is_some())
                && !shown_vaults.iter().any(|(v, _)| v == key)
        };
        let refused = |(at, key): &(u64, Address)| *at <= slot && reads(key) && *at >= from(key);
        // Of the writes let go whose address is not known, one of any
        // account counts from the state before's slot at the earliest: the
        // copy of a mint is of the slot it was last written at, often long
        // before, and one mark past it would leave every pool that reads
        // that mint unjudged for good. A write refused below the copy's
        // slot, or before the copy was kept, moved nothing of it.
        let any = |key: &Address| from(key).max(published);
        let mut keys = std::iter::once(pool).chain(state.bound.iter().map(|b| &b.key));
        if held.older.iter().any(refused)
            || keys.any(|key| reads(key) && held.older_lost.since(key, from(key), any(key)))
        {
            return Err(NoBefore::OtherWriter);
        }
        // Every transaction told as handing the pool's own account, writable,
        // to its program from the slot the state before was published at to the fill's
        // published it in its slot: a write of it that never came moved
        // what no publish shows, the state before's as the slot's. Its
        // other accounts are not looked at: most trades take accounts
        // writable that they leave as they were (arrays of ticks or bins
        // not crossed), and a write of the same bytes publishes nothing.
        let unpublished = |(at, (cause, key)): &(u64, ([u8; 8], Address))| {
            *at >= published
                && *at <= slot
                && key == pool
                && !list.iter().any(|k| k.at == (*at, Some(*cause)))
        };
        if held.writers_lost.since(pool, published, published)
            || held.writers.iter().any(unpublished)
        {
            return Err(NoBefore::OtherWriter);
        }
        let vault = |k: &Address| shown_vaults.iter().any(|(v, _)| v == k);
        // An account of the state before unverified at the fill's
        // boundary: it may lack a write a hole lost, though the state was
        // published past the hole (by a write of another account it
        // reads). The vaults the balances shown prove aside.
        if kept.unverified.iter().any(|k| !vault(k)) {
            return Err(NoBefore::OtherWriter);
        }
        // A live account whose bytes moved in the slot: a write that left
        // them as they were says the same of the moment before it.
        if (kept.lives.iter()).any(|(k, live)| live.since >= slot && !vault(k)) {
            return Err(NoBefore::LiveWritten);
        }
        // A live account moved in the slot after the trade's boundary:
        // the copy kept is the one before it only by the feed's order
        // within the slot, so the cell is read as it is now. A move of a
        // later slot hides whether the fill's had one, and gives none too;
        // so does a cell not held now: forgotten and read again, it keeps
        // no slot of what was written. One read as the trade found it
        // ([`Kept::found`]), whose copy kept is the one before the trade's
        // boundary: its writes that moved it are remembered, and only
        // another transaction's in the slot gives none, or one that may
        // never have come.
        let written_since = state.bound.iter().any(|b| match b.bind {
            Bind::Live(cell) if !vault(&b.key) => {
                let now = self.reads.live(cell);
                if matches!(now.held, Held::NotHeld) {
                    return true;
                }
                if !kept.found.contains(&b.key) {
                    return now.since >= slot;
                }
                now.came >= slot
                    || held.shared_lost >= slot
                    || held.shared.iter().any(|(at, (cause, c))| {
                        *at == slot && *c == cell && *cause != Some(signature)
                    })
            }
            _ => false,
        });
        if written_since {
            return Err(NoBefore::LiveWritten);
        }
        Ok(Before {
            state,
            shown: shown_vaults,
            published,
            holes: kept.holes,
            lives: kept.lives.clone(),
            // The clock of the fill's own slot, where a boundary found it
            // since: a transaction can come before its slot's clock.
            clock: held
                .clocks
                .iter()
                .rev()
                .find(|(at, _)| *at == slot)
                .map(|(_, clock)| *clock)
                // One of a later slot is not the trade's: a price that
                // moves with the time is another on it.
                .or(kept.clock.filter(|clock| clock.slot <= slot)),
            outside: AtomicBool::new(false),
        })
    }
}

#[cfg(test)]
mod tests {
    use dad_ingest::{Follower, SlotSeen, SlotStatus};
    use dad_store::Origin;
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::KIT_VAULTS;
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
    use dad_venue::{Mode, Query, Walk};

    use super::*;
    use crate::api::kit::*;
    use crate::IndexFollower;

    /// The pool's accounts written at `slot` by the transaction `cause`
    /// (none where `None`), its reserves `reserves`, then its boundary.
    fn trade(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        reserves: [u64; 2],
        slot: u64,
        cause: Option<u8>,
    ) {
        trade_of(w, f, spec, reserves, slot, cause, &accounts_of(spec));
    }

    /// [`trade`], but for its boundary, which a writer late passes over.
    fn passed_over(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        reserves: [u64; 2],
        slot: u64,
        cause: Option<u8>,
    ) {
        put_of(w, f, spec, reserves, slot, cause, &accounts_of(spec));
    }

    /// [`trade`], writing `keys` alone.
    fn trade_of(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        reserves: [u64; 2],
        slot: u64,
        cause: Option<u8>,
        keys: &[Address],
    ) {
        put_of(w, f, spec, reserves, slot, cause, keys);
        f.boundary(w);
    }

    /// The writes of [`trade_of`], with no boundary after them.
    fn put_of(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        reserves: [u64; 2],
        slot: u64,
        cause: Option<u8>,
        keys: &[Address],
    ) {
        let mut chain = Chain::new();
        VaultsSpec { reserves, ..*spec }.put(&mut chain);
        w.slot(&SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        });
        for &key in keys {
            let mut write = write(key, &account_of(&chain, &key), slot);
            write.cause = cause.map(|c| [c; 8]);
            let role = f.role(&write);
            let put = w.put(write.clone(), role, Origin::Feed);
            f.written(w, &put, &write);
        }
    }

    /// [`trade`], writing the pool's two vaults alone.
    fn trade_vaults(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        reserves: [u64; 2],
        slot: u64,
        cause: Option<u8>,
    ) {
        let vaults = [spec.state.base_vault, spec.state.quote_vault];
        trade_of(w, f, spec, reserves, slot, cause, &vaults);
    }

    /// What the state before pays for 1,000 of the base, exact-in.
    fn pays(before: &Before, spec: &VaultsSpec) -> u64 {
        let clock = before.clock().unwrap_or(dad_testkit::CLOCK);
        before
            .pool()
            .quote(&Query {
                accounts: before,
                clock: &clock,
                input: spec.state.base,
                amount: 1_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .unwrap()
            .amount
    }

    fn parts_kept(every: u32) -> (Arc<Store>, Arc<Index>) {
        let (store, index, _) = parts();
        index.keep_befores(every);
        (store, index)
    }

    /// What the pool's latest published state pays for 1,000 of the base.
    fn published_pays(index: &Index, spec: &VaultsSpec) -> u64 {
        use dad_search::market::{Market, Pinned};
        let pin = (0..index.pool_count.load(Ordering::Relaxed))
            .filter_map(|p| index.pool(PoolId(p)))
            .find(|pin| pin.held().key == spec.key)
            .expect("published");
        let held = pin.held();
        held.pool
            .quote(&Query {
                accounts: held.accounts,
                clock: &dad_testkit::CLOCK,
                input: spec.state.base,
                amount: 1_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .unwrap()
            .amount
    }

    /// **A state before that holds a write of a slot the chain left is
    /// not judged**, read again since or not: the trade of slot 11 found
    /// the state written at 10; 10 is then said left, and read again: the
    /// fill is not judged (red: judged on a fork's write).
    #[test]
    fn a_state_holding_a_write_of_a_left_slot_is_not_judged() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(4), mint(1), mint(2), [1_000_000, 2_000_000]);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 11, Some(2));
        assert!(index.before(&spec.key, 11, [2; 8]).is_ok());
        assert!(w.dead(10));
        f.boundary(&mut w);
        w.alive(10);
        f.boundary(&mut w);
        assert_eq!(
            index.before(&spec.key, 11, [2; 8]).err(),
            Some(NoBefore::OtherWriter)
        );
    }

    /// **A state before that holds an account written past the fill's
    /// slot is not the one the fill found**: a node ahead of the feed read
    /// the pool's vaults at slot 40 while the writer was at slot 10; the
    /// trades of slots 11 and 12 left balances older than the read, and
    /// their boundaries published the pool again on it. The trade of slot
    /// 12 found the state of slot 11, not one of slot 40 (red: judged on
    /// the read).
    #[test]
    fn a_state_holding_a_read_ahead_of_the_fill_is_not_the_one_it_found() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(3), mint(1), mint(2), [1_000_000, 2_000_000]);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        let mut chain = Chain::new();
        VaultsSpec {
            reserves: [1_500_000, 1_400_000],
            ..spec
        }
        .put(&mut chain);
        let vaults = [spec.state.base_vault, spec.state.quote_vault];
        for key in vaults {
            let write = write(key, &account_of(&chain, &key), 40);
            let role = f.role(&write);
            let put = w.put(write.clone(), role, Origin::Read);
            f.written(&mut w, &put, &write);
        }
        f.boundary(&mut w);
        for (slot, cause) in [(11u64, 2u8), (12, 3)] {
            w.slot(&SlotSeen {
                slot,
                parent: None,
                status: SlotStatus::Processed,
            });
            let balance = |account| BalanceWrite {
                account,
                mint: mint(1),
                wallet: spec.key,
                token_program: TOKEN_PROGRAM,
                amount: 1,
                before: Some(1),
                slot,
                tx_index: 0,
            };
            let tx = dad_ingest::TxSeen {
                signature: [cause; 64],
                slot,
                index: 0,
                ok: true,
                keys: vec![spec.key],
                writable: vec![true],
                signers: None,
                instructions: Vec::new(),
                balances: vaults.map(balance).to_vec(),
            };
            f.transaction(&mut w, &tx);
            f.boundary(&mut w);
        }
        assert_eq!(
            index.before(&spec.key, 12, [3; 8]).err(),
            Some(NoBefore::Unproven)
        );
    }

    /// The state before a transaction's boundary is given,
    /// not the latest: the state published before it, which pays what the
    /// transaction found, where the latest pays what it left.
    #[test]
    fn the_state_a_transaction_found_is_the_one_before_its_boundary() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 2_000_000]);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        let found = published_pays(&index, &spec);
        trade(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 11, Some(2));
        let left = published_pays(&index, &spec);
        assert_ne!(found, left, "the transaction moved the pool");
        let before = index.before(&spec.key, 11, [2; 8]).expect("proven");
        assert_eq!(pays(&before, &spec), found);
        assert!(!before.read_outside());
        assert_eq!(
            index.before(&spec.key, 12, [3; 8]).err(),
            Some(NoBefore::NotKept)
        );
        assert_eq!(index.befores().held, 2);
        assert_eq!(
            index.befores().tracked,
            1,
            "one pool kept, its last publish remembered"
        );
    }

    /// The chain's clock written into the store at `slot`.
    fn tick(w: &mut dad_ingest::Writer<'_>, f: &mut IndexFollower, slot: u64) {
        let mut bytes = vec![0u8; 40];
        bytes[..8].copy_from_slice(&slot.to_le_bytes());
        bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
        bytes[32..40].copy_from_slice(&(1_780_000_000 + slot as i64).to_le_bytes());
        let mut chain = Chain::new();
        let clock = dad_testkit::accounts::account(crate::bound::SYSVAR_OWNER, bytes, 1);
        chain.put(dad_token::address::CLOCK_SYSVAR, clock);
        feed(w, f, &chain, &[dad_token::address::CLOCK_SYSVAR], slot);
    }

    /// **A trade the feed streamed before its slot's clock is given its
    /// slot's clock**, once a boundary found it: the one held at its
    /// boundary was the slot before's, a second behind, on which a pool
    /// whose fee moves with the time prices another fee than the program
    /// did. A slot whose clock no boundary found keeps the one held at
    /// its boundary, but one of a later slot, held where the feed told the
    /// trade late: none is given.
    ///
    /// Red (a later slot's kept): slot 15's clock, for a trade of slot 13.
    #[test]
    fn a_trade_streamed_before_its_slots_clock_is_given_its_slots_clock() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 2_000_000]);
        tick(&mut w, &mut f, 9);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        tick(&mut w, &mut f, 10);
        trade(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 11, Some(2));
        let slot_of = |slot, cause| {
            let before = index.before(&spec.key, slot, cause).expect("proven");
            before.clock().map(|c| (c.slot, c.unix_timestamp))
        };
        assert_eq!(slot_of(11, [2; 8]), Some((10, 1_780_000_010)), "held");
        tick(&mut w, &mut f, 11);
        trade(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 12, Some(3));
        assert_eq!(slot_of(11, [2; 8]), Some((11, 1_780_000_011)), "its slot's");
        assert_eq!(slot_of(12, [3; 8]), Some((11, 1_780_000_011)), "none found");
        tick(&mut w, &mut f, 15);
        trade(&mut w, &mut f, &spec, [1_003_000, 1_994_000], 13, Some(4));
        assert_eq!(slot_of(13, [4; 8]), None, "a later slot's");
    }

    /// Another transaction that published the pool in the slot, a state
    /// before published in the slot, a boundary of no signature, the
    /// first state, and one no transaction published: each says why.
    #[test]
    fn a_state_before_is_given_only_where_it_is_proven() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(2), mint(1), mint(2), [1_000_000, 2_000_000]);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        assert_eq!(
            index.before(&spec.key, 10, [1; 8]).err(),
            Some(NoBefore::First)
        );
        trade(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
        trade(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 20, Some(3));
        assert_eq!(
            index.before(&spec.key, 20, [2; 8]).err(),
            Some(NoBefore::OtherWriter),
            "a later writer in the slot"
        );
        assert_eq!(
            index.before(&spec.key, 20, [3; 8]).err(),
            Some(NoBefore::OtherWriter),
            "an earlier writer in the slot"
        );
        trade(&mut w, &mut f, &spec, [1_003_000, 1_994_000], 30, None);
        assert_eq!(
            index.before(&spec.key, 30, [4; 8]).err(),
            Some(NoBefore::NoCause)
        );
        trade(&mut w, &mut f, &spec, [1_004_000, 1_992_000], 40, Some(5));
        assert_eq!(
            index.before(&spec.key, 40, [5; 8]).err(),
            Some(NoBefore::Unproven),
            "the state before was no transaction's"
        );
        trade(&mut w, &mut f, &spec, [1_005_000, 1_990_000], 50, Some(6));
        assert!(index.before(&spec.key, 50, [6; 8]).is_ok());
        assert_eq!(
            index.before(&spec.key, 50, [7; 8]).err(),
            Some(NoBefore::OtherWriter),
            "a transaction of the slot that did not publish the pool"
        );
        assert_eq!(
            index.before(&spec.key, 51, [7; 8]).err(),
            Some(NoBefore::NotKept)
        );
    }

    /// **Transactions published at one boundary judge none**: the writer
    /// late passed over the boundary between two, so the state before is
    /// what the first found and the one published is what the last left. No
    /// fill of either is given it, though the last is the boundary's, nor
    /// the next one's, whose state before no one transaction published; the
    /// one after is proven again.
    ///
    /// Red (the boundary named by its last transaction): the second fill
    /// was given the state the first found.
    #[test]
    fn transactions_published_at_one_boundary_judge_no_fill() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000_000, 2_000_000]);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        passed_over(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 11, Some(2));
        trade(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 11, Some(3));
        let left = published_pays(&index, &spec);
        for cause in [2, 3] {
            assert_eq!(
                index.before(&spec.key, 11, [cause; 8]).err(),
                Some(NoBefore::NoCause)
            );
        }
        trade(&mut w, &mut f, &spec, [1_003_000, 1_994_000], 12, Some(4));
        assert_eq!(
            index.before(&spec.key, 12, [4; 8]).err(),
            Some(NoBefore::Unproven)
        );
        assert_ne!(left, published_pays(&index, &spec), "the last one's state");
        let found = published_pays(&index, &spec);
        trade(&mut w, &mut f, &spec, [1_004_000, 1_992_000], 13, Some(5));
        let before = index.before(&spec.key, 13, [5; 8]).expect("proven");
        assert_eq!(pays(&before, &spec), found);
    }

    /// The balances of `spec`'s two vaults a transaction at `slot` shows
    /// before it: `before`.
    fn shown(spec: &VaultsSpec, before: [u64; 2], slot: u64) -> Vec<BalanceWrite> {
        let s = &spec.state;
        [
            (s.base_vault, s.base, before[0]),
            (s.quote_vault, s.quote, before[1]),
        ]
        .map(|(account, mint, before)| BalanceWrite {
            account,
            mint,
            wallet: spec.key,
            token_program: dad_token::address::TOKEN_PROGRAM,
            amount: 0,
            before: Some(before),
            slot,
            tx_index: 0,
        })
        .to_vec()
    }

    /// The kit's vaults, as its module names them on the pool's account.
    fn named(pool: &Account, _: u16) -> Option<[Address; 2]> {
        let n = dad_venue::Venue::names(&KIT_VAULTS, dad_store::Role::Pool, &pool.data)?;
        Some([n.vaults[0]?, n.vaults[1]?])
    }

    /// **Two trades of one vault pool in one slot are each proven by their
    /// own balances before**: each is given the state it found, its vaults
    /// what its transaction shows, where the order within the slot alone
    /// gave none. Without the balances, and with balances that are not
    /// those accounts' (another mint's, another owner's, none before),
    /// still `other_writer`.
    ///
    /// Red (the balances not read): `other_writer` for both.
    #[test]
    fn two_trades_of_a_slot_are_proven_by_their_own_balances() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(3), mint(1), mint(2), [1_000_000, 2_000_000]);
        let r = [
            [1_000_000, 2_000_000],
            [1_001_000, 1_998_000],
            [1_002_000, 1_996_000],
            [1_003_000, 1_994_000],
        ];
        trade(&mut w, &mut f, &spec, r[0], 10, Some(1));
        trade(&mut w, &mut f, &spec, r[1], 20, Some(2));
        let first = published_pays(&index, &spec);
        trade(&mut w, &mut f, &spec, r[2], 30, Some(3));
        let second = published_pays(&index, &spec);
        trade(&mut w, &mut f, &spec, r[3], 30, Some(4));
        assert_ne!(first, second);
        for (sig, before, pays_then) in [([3; 8], r[1], first), ([4; 8], r[2], second)] {
            assert_eq!(
                index.before(&spec.key, 30, sig).err(),
                Some(NoBefore::OtherWriter)
            );
            let got = index
                .before_shown(&spec.key, 30, sig, &shown(&spec, before, 30), &[], &named)
                .expect("proven by its balances");
            assert_eq!(pays(&got, &spec), pays_then);
            assert!(!got.read_outside());
            // Balances that are another account's prove nothing.
            let lies: [fn(&mut BalanceWrite); 5] = [
                |b| b.mint = mint(9),
                |b| b.wallet = pool_key(9),
                |b| b.token_program = dad_token::address::TOKEN_2022_PROGRAM,
                |b| b.before = None,
                |b| b.account = pool_key(9),
            ];
            for lie in lies {
                let mut told = shown(&spec, before, 30);
                lie(&mut told[1]);
                assert_eq!(
                    index
                        .before_shown(&spec.key, 30, sig, &told, &[], &named)
                        .err(),
                    Some(NoBefore::OtherWriter)
                );
            }
            assert_eq!(
                index
                    .before_shown(&spec.key, 30, sig, &shown(&spec, before, 31), &[], &named)
                    .err(),
                Some(NoBefore::OtherWriter),
                "balances of another slot"
            );
            assert_eq!(
                index
                    .before_shown(
                        &spec.key,
                        30,
                        sig,
                        &shown(&spec, before, 30),
                        &[],
                        &|_, _| None
                    )
                    .err(),
                Some(NoBefore::OtherWriter),
                "no vaults named"
            );
        }
    }

    /// **A slot whose publishes moved more than the vaults leaves the
    /// order within it the only proof**: the pool's own account written
    /// in the slot, by another transaction, after the trade or before it,
    /// and `other_writer` stays whatever the balances show; a publish of
    /// the slot that named no transaction is `no_cause` as before.
    ///
    /// Red (the vaults alone checked of the trade's own publish): the
    /// pool's account written after it is judged.
    #[test]
    fn a_pool_account_written_in_the_slot_is_still_another_writer() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(4), mint(1), mint(2), [1_000_000, 2_000_000]);
        let r = [
            [1_000_000, 2_000_000],
            [1_001_000, 1_998_000],
            [1_002_000, 1_996_000],
        ];
        trade(&mut w, &mut f, &spec, r[0], 10, Some(1));
        trade(&mut w, &mut f, &spec, r[1], 20, Some(2));
        trade(&mut w, &mut f, &spec, r[2], 30, Some(3));
        // Another transaction of the slot sets the pool's fee.
        let mut fee = spec;
        fee.state.fee_bps = 31;
        fee.reserves = r[2];
        trade_of(&mut w, &mut f, &fee, r[2], 30, Some(4), &[spec.key]);
        assert_eq!(
            index
                .before_shown(&spec.key, 30, [3; 8], &shown(&spec, r[1], 30), &[], &named)
                .err(),
            Some(NoBefore::OtherWriter),
            "the pool's account written after the trade"
        );
        trade(&mut w, &mut f, &fee, [1_003_000, 1_994_000], 30, Some(5));
        assert_eq!(
            index
                .before_shown(&spec.key, 30, [5; 8], &shown(&spec, r[2], 30), &[], &named)
                .err(),
            Some(NoBefore::OtherWriter),
            "the pool's account written before the trade"
        );
        // A publish of the slot that named no transaction.
        trade(&mut w, &mut f, &fee, [1_004_000, 1_992_000], 40, Some(6));
        trade(&mut w, &mut f, &fee, [1_005_000, 1_990_000], 40, None);
        assert_eq!(
            index
                .before_shown(
                    &spec.key,
                    40,
                    [6; 8],
                    &shown(&spec, [1_003_000, 1_994_000], 40),
                    &[],
                    &named
                )
                .err(),
            Some(NoBefore::NoCause)
        );
    }

    /// **A vault's balance stands for its account only where its amount is
    /// all a transfer moves of it**: a token account of the balance's
    /// mint, owner and program, plain, or of Token-2022 with extensions no
    /// transfer moves; not one that withholds a transfer fee, whose
    /// withheld amount moves with each trade and no balance shows.
    ///
    /// Red (the extensions not read): the withholding vault replaced.
    #[test]
    fn a_vault_that_withholds_fees_is_not_replaced_by_its_balance() {
        let mint = mint(1);
        let owner = pool_key(1);
        let balance = |program| BalanceWrite {
            account: pool_key(2),
            mint,
            wallet: owner,
            token_program: program,
            amount: 0,
            before: Some(77),
            slot: 1,
            tx_index: 0,
        };
        let token = dad_testkit::accounts::token_account(&mint, &owner, 5, &TOKEN_PROGRAM);
        let replaced = shown_as(&token, &balance(TOKEN_PROGRAM)).expect("plain");
        let read = dad_token::account::decode(&replaced.data, &TOKEN_PROGRAM).unwrap();
        assert_eq!(read.amount, 77);
        assert_eq!(replaced.data[72..], token.data[72..]);
        // Of Token-2022, with an extension: the account type's byte, then
        // the extension's type, length and value.
        let with = |kind: u16, value: &[u8]| {
            let mut a = dad_testkit::accounts::token_account(&mint, &owner, 5, &TOKEN_2022_PROGRAM);
            let mut d = a.data.to_vec();
            d.push(2);
            d.extend_from_slice(&kind.to_le_bytes());
            d.extend_from_slice(&(value.len() as u16).to_le_bytes());
            d.extend_from_slice(value);
            a.data = Arc::from(d);
            a
        };
        let b22 = balance(TOKEN_2022_PROGRAM);
        let immutable = with(7, &[]);
        assert_eq!(
            shown_as(&immutable, &b22).map(|a| a.data[64..72].to_vec()),
            Some(77u64.to_le_bytes().to_vec()),
            "an immutable owner moves nothing"
        );
        let withholds = with(2, &9u64.to_le_bytes());
        assert!(shown_as(&withholds, &b22).is_none(), "a withheld fee");
        // A balance that is not the account's.
        assert!(shown_as(&token, &b22).is_none(), "another program's");
        assert!(shown_as(&immutable, &balance(TOKEN_PROGRAM)).is_none());
    }

    /// **The balances before are what is judged on**, not the vaults of
    /// the state the slot's order gave: balances that differ from the
    /// published state's vaults (as where the feed's order within the slot
    /// is not the chain's) price as those balances.
    ///
    /// Red (the balances shown not read by [`Before::get`]): priced on the
    /// published vaults.
    #[test]
    fn the_vaults_judged_are_the_balances_shown() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(6), mint(1), mint(2), [1_000_000, 2_000_000]);
        let r = [
            [1_000_000, 2_000_000],
            [1_001_000, 1_998_000],
            [1_002_000, 1_996_000],
            [1_003_000, 1_994_000],
        ];
        trade(&mut w, &mut f, &spec, r[0], 10, Some(1));
        let zero = published_pays(&index, &spec);
        trade(&mut w, &mut f, &spec, r[1], 20, Some(2));
        let first = published_pays(&index, &spec);
        trade(&mut w, &mut f, &spec, r[2], 30, Some(3));
        trade(&mut w, &mut f, &spec, r[3], 30, Some(4));
        assert_ne!(zero, first);
        let got = index
            .before_shown(&spec.key, 30, [3; 8], &shown(&spec, r[0], 30), &[], &named)
            .expect("proven by its balances");
        assert_eq!(pays(&got, &spec), zero, "priced on the balances shown");
    }

    /// **A publish of the slot let go leaves the slot's order unproven**:
    /// the pool's own account written by the slot's first transaction, its
    /// publish then let go for room, and the two vault trades after it
    /// still `other_writer`, the first kept publish of the slot being on a
    /// state of the slot itself, not of an earlier one.
    ///
    /// Red (the first kept publish of the slot not looked at): judged.
    #[test]
    fn a_publish_of_the_slot_let_go_leaves_its_order_unproven() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(9), mint(1), mint(2), [1_000_000, 2_000_000]);
        let r = [1_002_000, 1_996_000];
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
        let mut fee = spec;
        fee.state.fee_bps = 31;
        fee.reserves = [1_001_000, 1_998_000];
        trade_of(&mut w, &mut f, &fee, fee.reserves, 30, Some(3), &[spec.key]);
        trade_vaults(&mut w, &mut f, &fee, r, 30, Some(4));
        trade_vaults(&mut w, &mut f, &fee, [1_003_000, 1_994_000], 30, Some(5));
        let told = shown(&spec, fee.reserves, 30);
        assert_eq!(
            index
                .before_shown(&spec.key, 30, [4; 8], &told, &[], &named)
                .err(),
            Some(NoBefore::OtherWriter),
            "the pool's account written in the slot"
        );
        lock(&index.befores.held)
            .by_pool
            .get_mut(&spec.key)
            .unwrap()
            .retain(|k| k.at.1 != Some([3; 8]));
        assert_eq!(
            index
                .before_shown(&spec.key, 30, [4; 8], &told, &[], &named)
                .err(),
            Some(NoBefore::OtherWriter),
            "the slot's publish that wrote it let go"
        );
    }

    /// **A publish of the slot with no state before proves nothing of what
    /// it moved**: kept as the writer keeps one of a pool opened again in
    /// the slot (no state before, no publish before remembered), the
    /// trade after it is `other_writer`, where with that publish kept as
    /// a plain trade it is judged.
    ///
    /// Red (a publish with no state before taken as moving only the
    /// vaults): judged.
    #[test]
    fn a_publish_of_the_slot_with_no_state_before_proves_nothing() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(10), mint(1), mint(2), [1_000_000, 2_000_000]);
        let r = [
            [1_000_000, 2_000_000],
            [1_001_000, 1_998_000],
            [1_002_000, 1_996_000],
            [1_003_000, 1_994_000],
            [1_004_000, 1_992_000],
        ];
        trade(&mut w, &mut f, &spec, r[0], 10, Some(1));
        trade(&mut w, &mut f, &spec, r[1], 20, Some(2));
        trade(&mut w, &mut f, &spec, r[2], 30, Some(3));
        trade(&mut w, &mut f, &spec, r[3], 30, Some(4));
        trade(&mut w, &mut f, &spec, r[4], 30, Some(5));
        let told = shown(&spec, r[3], 30);
        assert!(index
            .before_shown(&spec.key, 30, [5; 8], &told, &[], &named)
            .is_ok());
        for k in lock(&index.befores.held)
            .by_pool
            .get_mut(&spec.key)
            .unwrap()
        {
            if k.at.1 == Some([4; 8]) {
                (k.prev, k.prev_at, k.moved) = (None, None, None);
            }
        }
        assert_eq!(
            index
                .before_shown(&spec.key, 30, [5; 8], &told, &[], &named)
                .err(),
            Some(NoBefore::OtherWriter)
        );
    }

    /// **An account that left the list moved**, as one that came or
    /// changed bytes; one of the same bytes in another allocation did not.
    ///
    /// Red (those that left not counted): nothing moved.
    #[test]
    fn an_account_that_left_the_list_moved() {
        let account = |n: u64| {
            dad_testkit::accounts::token_account(&mint(1), &pool_key(1), n, &TOKEN_PROGRAM)
        };
        let own = |n: u8, amount: u64| Bound {
            key: Address::new_from_array([n; 32]),
            slot: crate::state::At::new(1),
            bind: Bind::Own(account(amount)),
        };
        let key = |n: u8| Address::new_from_array([n; 32]);
        let prev = [own(1, 5), own(2, 6)];
        assert_eq!(moved_of(&prev, &[own(1, 5)]), vec![key(2)], "left");
        assert_eq!(
            moved_of(&prev, &[own(1, 5), own(2, 6), own(3, 7)]),
            vec![key(3)],
            "came"
        );
        assert_eq!(
            moved_of(&prev, &[own(1, 5), own(2, 8)]),
            vec![key(2)],
            "changed"
        );
        assert!(
            moved_of(&prev, &[own(1, 5), own(2, 6)]).is_empty(),
            "the same bytes"
        );
    }

    /// **The transaction `cause` at `slot`, at `index` in it**, as a
    /// provider tells it: its balances put first, then told, every key
    /// writable.
    fn seen_tx_with(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        slot: u64,
        cause: u8,
        index: u32,
        balances: Vec<BalanceWrite>,
        keys: Vec<Address>,
    ) {
        for b in &balances {
            w.put_balance(b);
        }
        let tx = dad_ingest::TxSeen {
            signature: [cause; 64],
            slot,
            index,
            ok: true,
            writable: vec![true; keys.len()],
            signers: None,
            keys,
            instructions: Vec::new(),
            balances,
        };
        Follower::transaction(f, w, &tx);
    }

    /// The balances of `spec`'s vaults in a trade from `before` to `after`,
    /// of the transaction at `index` in `slot`.
    fn balances(
        spec: &VaultsSpec,
        before: [u64; 2],
        after: [u64; 2],
        slot: u64,
        index: u32,
    ) -> Vec<BalanceWrite> {
        shown_at(spec, before, slot, index)
            .into_iter()
            .zip(after)
            .map(|(b, amount)| BalanceWrite { amount, ..b })
            .collect()
    }

    /// **The transaction `cause` at `slot`, at `index` in it**, as the
    /// feed tells it.
    fn seen_tx(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        slot: u64,
        cause: u8,
        index: u32,
    ) {
        let tx = dad_ingest::TxSeen {
            signature: [cause; 64],
            slot,
            index,
            ok: true,
            keys: Vec::new(),
            writable: Vec::new(),
            signers: None,
            instructions: Vec::new(),
            balances: Vec::new(),
        };
        Follower::transaction(f, w, &tx);
    }

    /// When a trade's transaction is told: before its writes, at its
    /// boundary; after it, at a boundary of its own; never.
    #[derive(Clone, Copy)]
    enum Told {
        Before(u32),
        After(u32),
        Never,
    }

    /// **A trade that writes the pool's own account** and its vaults,
    /// its fee `fee`, the vaults `reserves`: as a pool whose account moves
    /// at every trade.
    #[allow(clippy::too_many_arguments)]
    fn moving(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        reserves: [u64; 2],
        fee: u16,
        slot: u64,
        cause: u8,
        told: Told,
    ) {
        let mut s = *spec;
        s.state.fee_bps = fee;
        s.reserves = reserves;
        if let Told::Before(at) = told {
            seen_tx(w, f, slot, cause, at);
        }
        let keys = [s.key, s.state.base_vault, s.state.quote_vault];
        trade_of(w, f, &s, reserves, slot, Some(cause), &keys);
        if let Told::After(at) = told {
            seen_tx(w, f, slot, cause, at);
            f.boundary(w);
        }
    }

    /// [`shown`], of the transaction at `index` in its slot.
    fn shown_at(spec: &VaultsSpec, before: [u64; 2], slot: u64, index: u32) -> Vec<BalanceWrite> {
        shown(spec, before, slot)
            .into_iter()
            .map(|b| BalanceWrite {
                tx_index: index,
                ..b
            })
            .collect()
    }

    /// A pool kept, and the store and index that keep it.
    fn moving_pool(n: usize) -> (Arc<Store>, Arc<Index>, VaultsSpec) {
        let (store, index) = parts_kept(1);
        let spec = VaultsSpec::new(pool_key(n), mint(1), mint(2), [1_000_000, 2_000_000]);
        (store, index, spec)
    }

    /// `spec`'s pool traded at slots 10 and 20 by transactions 1 and 2:
    /// its state before at slot 30 is of an earlier slot's transaction.
    fn warmed(w: &mut dad_ingest::Writer<'_>, f: &mut IndexFollower, spec: &VaultsSpec) {
        trade(w, f, spec, [1_000_000, 2_000_000], 10, Some(1));
        trade(w, f, spec, [1_001_000, 1_998_000], 20, Some(2));
    }

    /// The reserves of the `n`-th trade of slot 30, from slot 20's.
    fn reserves(n: u64) -> [u64; 2] {
        [1_001_000 + 1_000 * n, 1_998_000 - 2_000 * n]
    }

    /// **Trades of a pool whose own account moves at every trade, in one
    /// slot, are each judged on the state the one before published**,
    /// the order within the slot proven by the transactions' places in
    /// it: two and three trades, each told at its boundary or after it,
    /// each given the state the trade before it left, which pays what
    /// that state paid when it was published; the transaction's own
    /// balances before, where the module names the vaults, agree.
    ///
    /// Red (the places not read): `other_writer` for each.
    #[test]
    fn trades_of_a_pool_whose_account_moves_are_judged_by_their_places() {
        for count in [2u8, 3] {
            let (store, index, spec) = moving_pool(20 + usize::from(count));
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            let mut then = Vec::new();
            for n in 0..count {
                then.push(published_pays(&index, &spec));
                let at = 5 + 2 * u32::from(n);
                let told = if n % 2 == 0 {
                    Told::After(at)
                } else {
                    Told::Before(at)
                };
                let r = reserves(u64::from(n) + 1);
                moving(&mut w, &mut f, &spec, r, 30 + u16::from(n), 30, 3 + n, told);
            }
            assert_ne!(then[0], then[1], "the trades moved the pool");
            for n in 0..count {
                let sig = [3 + n; 8];
                let alone = index.before(&spec.key, 30, sig).expect("in order");
                assert_eq!(pays(&alone, &spec), then[usize::from(n)], "{count}: {n}");
                let at = 5 + 2 * u32::from(n);
                let told = shown_at(&spec, reserves(u64::from(n)), 30, at);
                let got = index
                    .before_shown(&spec.key, 30, sig, &told, &[], &named)
                    .expect("in order, its balances agree");
                assert_eq!(pays(&got, &spec), then[usize::from(n)]);
                assert!(!got.read_outside());
            }
        }
    }

    /// **A write of the slot before the fill's that comes after the
    /// fill's own write leaves no state before**: a pool whose
    /// trades write its two vaults alone, its last trade of slot 30
    /// streamed after the one trade of slot 31, its transaction not told.
    /// The state published before slot 31's trade is the one of slot 30's
    /// first trade, which the chain had moved on from before slot 31's
    /// trade found it: the late write, refused as older than slot 31's,
    /// says so, and slot 31's fill is not judged on the state without it
    /// (it was, an AMM pool quoted 25 bps under the program and held
    /// out of routes).
    ///
    /// Red without the refusals of the slots before the fill's read: the
    /// state of slot 30's first trade is given.
    #[test]
    fn a_write_of_the_slot_before_come_after_the_fill_gives_no_state_before() {
        let (store, index, spec) = moving_pool(90);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        trade_vaults(&mut w, &mut f, &spec, reserves(1), 30, Some(3));
        let first = published_pays(&index, &spec);
        trade_vaults(&mut w, &mut f, &spec, reserves(3), 31, Some(5));
        let before = index.before(&spec.key, 31, [5; 8]).unwrap();
        assert_eq!(pays(&before, &spec), first, "slot 30's first trade");
        // Slot 30's second trade, streamed late.
        trade_vaults(&mut w, &mut f, &spec, reserves(2), 30, Some(4));
        assert_eq!(
            index.before(&spec.key, 31, [5; 8]).err(),
            Some(NoBefore::OtherWriter)
        );
        // The trades of slot 30 are not proven either, and a later slot's,
        // its state before published past the late write, is.
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter)
        );
        trade_vaults(&mut w, &mut f, &spec, reserves(4), 32, Some(6));
        assert!(index.before(&spec.key, 32, [6; 8]).is_ok());
    }

    /// **Where the order within the slot is not proven, no state before
    /// is given**: the places falling, a publish of the slot let go (the
    /// first, or one between), a transaction never told, a write of the
    /// slot refused as older than one held, balances before that are not
    /// the state before's or are another transaction's, each
    /// `other_writer`; a mint read live written between the trades,
    /// `live_written`.
    ///
    /// Red, each on its own case: the places not compared, the chain of
    /// publishes not followed, a place absent taken, the refusals not
    /// read, the balances not compared, their transaction not compared.
    #[test]
    fn an_order_within_the_slot_not_proven_gives_no_state_before() {
        let other = Some(NoBefore::OtherWriter);
        // The places falling.
        let (store, index, spec) = moving_pool(30);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::After(9),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::After(4),
        );
        for sig in [[3; 8], [4; 8]] {
            assert_eq!(index.before(&spec.key, 30, sig).err(), other, "falling");
        }
        drop((f, w));
        // A publish of the slot let go: the first, or one between.
        for gone in [3u8, 4] {
            let (store, index, spec) = moving_pool(31 + usize::from(gone));
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            for n in 0..3u8 {
                let at = Told::After(5 + u32::from(n));
                let r = reserves(u64::from(n) + 1);
                moving(&mut w, &mut f, &spec, r, 31 + u16::from(n), 30, 3 + n, at);
            }
            assert!(index.before(&spec.key, 30, [5; 8]).is_ok());
            lock(&index.befores.held)
                .by_pool
                .get_mut(&spec.key)
                .unwrap()
                .retain(|k| k.at.1 != Some([gone; 8]));
            assert_eq!(
                index.before(&spec.key, 30, [5; 8]).err(),
                other,
                "{gone} let go"
            );
        }
        // A transaction never told.
        let (store, index, spec) = moving_pool(36);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        moving(&mut w, &mut f, &spec, reserves(2), 32, 30, 4, Told::Never);
        for sig in [[3; 8], [4; 8]] {
            assert_eq!(index.before(&spec.key, 30, sig).err(), other, "never told");
        }
        drop((f, w));
        // A write of the slot refused as older than one held: it came
        // after the pool's write of the next slot.
        let (store, index, spec) = moving_pool(37);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::After(5),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::After(6),
        );
        assert!(index.before(&spec.key, 30, [4; 8]).is_ok());
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(3),
            33,
            31,
            5,
            Told::After(1),
        );
        assert!(
            index.before(&spec.key, 30, [4; 8]).is_ok(),
            "the next slot moves nothing of it"
        );
        moving(&mut w, &mut f, &spec, reserves(3), 34, 30, 6, Told::Never);
        assert_eq!(index.before(&spec.key, 30, [4; 8]).err(), other, "older");
        assert_eq!(
            index.before(&spec.key, 31, [5; 8]).err(),
            other,
            "the next slot's: slot 30's write came after its trade"
        );
        drop((f, w));
        // Balances before that are not the state before's, or another
        // transaction's; the same, with the right ones, judged.
        let (store, index, spec) = moving_pool(38);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::After(5),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::After(6),
        );
        let shown_of = |r: [u64; 2], at: u32| {
            index
                .before_shown(
                    &spec.key,
                    30,
                    [4; 8],
                    &shown_at(&spec, r, 30, at),
                    &[],
                    &named,
                )
                .err()
        };
        assert_eq!(shown_of(reserves(1), 6), None);
        assert_eq!(
            shown_of([reserves(1)[0], reserves(1)[1] + 1], 6),
            other,
            "not its"
        );
        assert_eq!(shown_of(reserves(1), 5), other, "another transaction's");
        drop((f, w));
        // A mint read live, written between the two trades.
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(39), mint(1), mint(2), [1_000_000, 2_000_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::After(5),
        );
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok());
        seen_tx(&mut w, &mut f, 30, 7, 6);
        write_mint(&mut w, &mut f, &spec, 30, 7);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::After(8),
        );
        for sig in [[3; 8], [4; 8]] {
            assert_eq!(
                index.before(&spec.key, 30, sig).err(),
                Some(NoBefore::LiveWritten),
                "the mint written between"
            );
        }
    }

    /// **A live mint written after the trade, then forgotten before the
    /// look**: read again, its cell holds "not held" of no slot, which
    /// hides the write; a cell not held at the look gives no state before,
    /// on the order of the slot as on the trade alone.
    ///
    /// Red (a cell not held taken as unwritten): given, both.
    #[test]
    fn a_live_mint_written_then_forgotten_before_the_look() {
        let forgotten = |index: &Index, spec: &VaultsSpec| {
            let held = lock(&index.befores.held);
            let kept = held.by_pool.get(&spec.key).unwrap().back().unwrap();
            let prev = kept.prev.as_ref().unwrap();
            let Some(Bind::Live(cell)) = prev.bound(&spec.state.base).map(|b| b.bind.clone())
            else {
                panic!("the mint read live");
            };
            let cell = index.reads.live.get(cell).unwrap();
            cell.at.replace(Some(Arc::new(Live::NOT_HELD)));
        };
        for moves in [false, true] {
            let (store, index) = parts_kept(1);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            let spec = VaultsSpec::new(pool_key(42), mint(1), mint(2), [1_000_000, 2_000_000])
                .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
            trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
            trade_vaults(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
            let sig = if moves {
                moving(
                    &mut w,
                    &mut f,
                    &spec,
                    reserves(1),
                    31,
                    30,
                    3,
                    Told::After(5),
                );
                moving(
                    &mut w,
                    &mut f,
                    &spec,
                    reserves(2),
                    32,
                    30,
                    4,
                    Told::After(6),
                );
                [4; 8]
            } else {
                trade_vaults(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 30, Some(3));
                [3; 8]
            };
            assert!(index.before(&spec.key, 30, sig).is_ok(), "{moves}");
            write_mint(&mut w, &mut f, &spec, 30, 7);
            forgotten(&index, &spec);
            assert_eq!(
                index.before(&spec.key, 30, sig).err(),
                Some(NoBefore::LiveWritten),
                "the mint written after the trade, then forgotten ({moves})"
            );
        }
    }

    /// **A transaction seen at a boundary of its own, before its writes,
    /// gives its publish its place**: two trades of slot 30, each told and
    /// its boundary over before its writes come: the second is judged on
    /// the state the first left. Its writes in two boundaries, the
    /// transaction between them, the same.
    ///
    /// Red (a place kept only for the boundary it is seen at):
    /// `other_writer`, both.
    #[test]
    fn a_place_told_before_the_writes_is_theirs() {
        for between in [false, true] {
            let (store, index, spec) = moving_pool(95);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            for (n, cause, place) in [(1, 3, 5), (2, 4, 6)] {
                if between {
                    let half = [reserves(n)[0], reserves(n - 1)[1]];
                    trade_vaults(&mut w, &mut f, &spec, half, 30, Some(cause));
                }
                seen_tx(&mut w, &mut f, 30, cause, place);
                f.boundary(&mut w);
                let fee = 30 + n as u16;
                moving(
                    &mut w,
                    &mut f,
                    &spec,
                    reserves(n),
                    fee,
                    30,
                    cause,
                    Told::Never,
                );
            }
            let held = lock(&index.befores.held);
            let places: Vec<Option<u32>> = held.by_pool[&spec.key]
                .iter()
                .filter(|k| k.at.0 == 30)
                .map(|k| k.index)
                .collect();
            assert!(places.iter().all(Option::is_some), "{places:?} ({between})");
            drop(held);
            let before = index.before(&spec.key, 30, [4; 8]);
            assert!(before.is_ok(), "{:?} ({between})", before.err());
        }
    }

    /// **A transaction that hands the pool's account to no call of the
    /// program that owns it wrote nothing of it**: told in slot 30 as
    /// taking it writable, with calls of another program alone (as an
    /// arbitrage that looked and did not trade), or of the pool's on other
    /// accounts, the slot's next trade is judged; with a call of the pool's
    /// program on it, whose write never came, `other_writer`.
    ///
    /// Red (every transaction that takes it writable a writer of it):
    /// `other_writer`, all three.
    #[test]
    fn a_transaction_that_never_calls_the_pools_program_on_it_is_no_writer() {
        use dad_ingest::IxSeen;
        for (program, accounts, judged) in [
            (2, vec![0], true),
            (1, vec![2], true),
            (1, vec![2, 0], false),
        ] {
            let (store, index, spec) = moving_pool(96);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            let dad_store::Got::Present(own, ..) = store.get(&spec.key) else {
                panic!("the pool is held");
            };
            let tx = dad_ingest::TxSeen {
                signature: [9; 64],
                slot: 30,
                index: 5,
                ok: true,
                keys: vec![spec.key, own.owner, pool_key(9)],
                writable: vec![true, false, false],
                signers: None,
                instructions: vec![IxSeen {
                    program,
                    accounts: accounts.clone(),
                    data: Vec::new(),
                    outer: 0,
                    inner: None,
                    stack_height: None,
                }],
                balances: Vec::new(),
            };
            Follower::transaction(&mut f, &mut w, &tx);
            f.boundary(&mut w);
            moving(
                &mut w,
                &mut f,
                &spec,
                reserves(1),
                31,
                30,
                3,
                Told::Before(6),
            );
            let got = index.before(&spec.key, 30, [3; 8]).err();
            let want = (!judged).then_some(NoBefore::OtherWriter);
            assert_eq!(got, want, "{program} on {accounts:?}");
        }
    }

    /// **The tables that wait are counted at their entries**, in
    /// `index.before.waits`: a publish whose transaction was not told at
    /// its boundary waits, told after it or not, and stays counted until
    /// it ages out of [`WAIT_SLOTS`]; a
    /// write refused as older is counted while it is remembered. After
    /// every step the part holds the entries the two tables hold, and the
    /// bytes they take.
    ///
    /// Red (the tables not told to the ledger): the part holds nothing.
    #[test]
    fn the_tables_that_wait_are_counted_at_their_entries() {
        let (store, index, spec) = moving_pool(40);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let counted = |index: &Index| {
            let (ledger, _) = index.befores.counted.as_ref().unwrap();
            let part = ledger.report().part(BEFORE_WAITS.name).copied().unwrap();
            let held = lock(&index.befores.held);
            let entries = (held.waiting_order.len() + held.older.len()) as u64;
            let others = (held.places.len() + held.shared.len()) as u64;
            assert_eq!(
                (part.entries, part.bytes),
                (entries + others, waits_bytes(&held))
            );
            entries
        };
        assert_eq!(counted(&index), 0);
        warmed(&mut w, &mut f, &spec);
        assert_eq!(counted(&index), 1, "slot 20's waits, slot 10's aged out");
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::After(5),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::Before(6),
        );
        assert_eq!(counted(&index), 1, "slot 30's first waits, the next not");
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(3),
            33,
            31,
            5,
            Told::Before(1),
        );
        moving(&mut w, &mut f, &spec, reserves(3), 34, 30, 6, Told::Never);
        assert_eq!(counted(&index), 4, "three writes refused as older");
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(4),
            35,
            40,
            7,
            Told::Before(1),
        );
        assert_eq!(counted(&index), 3, "the waits aged out, the refusals kept");
    }

    /// What a kit pool of `reserves` at `fee` basis points pays for 1,000
    /// of the base, exact-in.
    fn kit_pays(reserves: [u64; 2], fee: u64) -> u64 {
        let net = 1_000 - (1_000 * fee).div_ceil(10_000);
        reserves[1] * net / (reserves[0] + net)
    }

    /// A pool that says its vaults are shared, kept by `index`.
    fn shared_pool(n: usize) -> VaultsSpec {
        VaultsSpec::new(pool_key(n), mint(1), mint(2), [1_000_000, 2_000_000]).shared(true)
    }

    /// `spec`'s pool traded at slot 10, at slot 20 by transaction 2 (its
    /// account moving to a fee of 31), and its vaults moved at slot 25 by
    /// transaction 9, another pool's trade.
    fn shared_warmed(w: &mut dad_ingest::Writer<'_>, f: &mut IndexFollower, spec: &VaultsSpec) {
        trade(w, f, spec, [1_000_000, 2_000_000], 10, Some(1));
        moving(w, f, spec, [1_001_000, 1_998_000], 31, 20, 2, Told::Never);
        trade_vaults(w, f, spec, [1_002_000, 1_996_000], 25, Some(9));
    }

    /// **A write of an account a pool reads as shared opens no pool
    /// again**: the pool's vaults, written by another transaction, publish
    /// nothing where the pool says they are shared, and once each where it
    /// does not; either way its published state pays on what they hold
    /// now.
    ///
    /// Red (shared accounts held by value): published again.
    #[test]
    fn a_write_of_a_shared_account_opens_no_pool_again() {
        for shared in [false, true] {
            let (store, index) = parts_kept(1);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            let spec = VaultsSpec::new(pool_key(60), mint(1), mint(2), [1_000_000, 2_000_000])
                .shared(shared);
            // The vaults held from the second trade: wanted from the first.
            trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
            trade_vaults(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 15, Some(1));
            let kept = index.befores().kept;
            for (n, slot) in [20u64, 21, 22].into_iter().enumerate() {
                let reserves = [1_001_000 + 1_000 * n as u64, 1_998_000 - 2_000 * n as u64];
                trade_vaults(&mut w, &mut f, &spec, reserves, slot, Some(9));
                assert_eq!(
                    published_pays(&index, &spec),
                    kit_pays(reserves, 30),
                    "{shared}"
                );
            }
            let again = if shared { 0 } else { 3 };
            assert_eq!(index.befores().kept, kept + again, "{shared}");
        }
    }

    /// **A fill of a pool that reads shared accounts is judged on them as
    /// the trade found them**: another pool's trade moved the vaults at
    /// slot 25 and published nothing; the trade of slot 30, which moves
    /// the pool's account and the vaults, is given the state of slot 20
    /// with the vaults of slot 25, and pays what those pay. Another
    /// transaction's write of a later slot leaves it so.
    ///
    /// Red (the copies kept as the trade's boundary left them): its own
    /// write, `live_written`.
    #[test]
    fn a_fill_is_judged_on_a_shared_account_as_the_trade_found_it() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = shared_pool(61);
        shared_warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            [1_003_000, 1_994_000],
            32,
            30,
            3,
            Told::Never,
        );
        let before = index.before(&spec.key, 30, [3; 8]).expect("judged");
        assert_eq!(pays(&before, &spec), kit_pays([1_002_000, 1_996_000], 31));
        assert!(!before.read_outside());
        trade_vaults(&mut w, &mut f, &spec, [1_004_000, 1_992_000], 31, Some(8));
        let before = index
            .before(&spec.key, 30, [3; 8])
            .expect("judged after a later write");
        assert_eq!(pays(&before, &spec), kit_pays([1_002_000, 1_996_000], 31));
    }

    /// **Another transaction's write of a shared account in the fill's
    /// slot proves nothing**, before the trade's boundary or after it: the
    /// order within the slot is the feed's. Nor does a shared account not
    /// held at the look, or forgotten and read again since: a write of it
    /// may never have come.
    ///
    /// Red (no write of a shared account remembered): the write after the
    /// boundary, and the one read again, given.
    #[test]
    fn another_writer_of_a_shared_account_in_the_slot_proves_nothing() {
        let live = Some(NoBefore::LiveWritten);
        for after in [false, true] {
            let (store, index) = parts_kept(1);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            let spec = shared_pool(62);
            shared_warmed(&mut w, &mut f, &spec);
            if !after {
                trade_vaults(&mut w, &mut f, &spec, [1_002_500, 1_995_000], 30, Some(9));
            }
            moving(
                &mut w,
                &mut f,
                &spec,
                [1_003_000, 1_994_000],
                32,
                30,
                3,
                Told::Never,
            );
            if after {
                trade_vaults(&mut w, &mut f, &spec, [1_003_500, 1_993_000], 30, Some(9));
            }
            assert_eq!(index.before(&spec.key, 30, [3; 8]).err(), live, "{after}");
        }
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = shared_pool(63);
        shared_warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            [1_003_000, 1_994_000],
            32,
            30,
            3,
            Told::Never,
        );
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok());
        let cell = {
            let held = lock(&index.befores.held);
            let kept = held.by_pool.get(&spec.key).unwrap().back().unwrap();
            let prev = kept.prev.as_ref().unwrap();
            let Some(Bind::Live(cell)) = prev.bound(&spec.state.base_vault).map(|b| b.bind.clone())
            else {
                panic!("the vault read live");
            };
            cell
        };
        let was = index
            .reads
            .live
            .get(cell)
            .unwrap()
            .at
            .replace(Some(Arc::new(Live::NOT_HELD)));
        assert_eq!(index.before(&spec.key, 30, [3; 8]).err(), live, "not held");
        index.reads.live.get(cell).unwrap().at.replace(was);
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok(), "held again");
        // Forgotten, then read again at slot 31 by the boundary of another
        // write: what the store missed in between may be of slot 30.
        index
            .reads
            .live
            .get(cell)
            .unwrap()
            .at
            .replace(Some(Arc::new(Live::NOT_HELD)));
        trade_vaults(&mut w, &mut f, &spec, [1_004_000, 1_992_000], 31, Some(8));
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            live,
            "read again"
        );
        assert!(index.before(&spec.key, 32, [3; 8]).is_err());
    }

    /// **A write of a shared account refused as older counts from the copy
    /// the trade found**: the state before is of slot 20 and the vaults'
    /// copies of slot 25. Refused at slot 22, the copy came after it:
    /// judged. At the copy's own slot, or between it and the fill's:
    /// `other_writer`. Each remembered, then let go at the table's cap by
    /// refusals of another account.
    ///
    /// Red (counted from the state before's slot): not judged at 22.
    #[test]
    fn a_shared_account_refused_before_the_copy_found_leaves_the_fill_judged() {
        for (at, given) in [(22, true), (25, false), (28, false)] {
            let (store, index) = parts_kept(1);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            let spec = shared_pool(64);
            shared_warmed(&mut w, &mut f, &spec);
            moving(
                &mut w,
                &mut f,
                &spec,
                [1_003_000, 1_994_000],
                32,
                30,
                3,
                Told::Never,
            );
            assert!(index.before(&spec.key, 30, [3; 8]).is_ok());
            index.befores.older(at, spec.state.base_vault);
            let judged = || index.before(&spec.key, 30, [3; 8]).is_ok();
            assert_eq!(judged(), given, "refused at {at}");
            for _ in 0..WAITING {
                index.befores.older(31, pool_key(99));
            }
            assert_eq!(judged(), given, "refused at {at}, let go");
        }
    }

    /// **What was let go of another pool leaves a fill judged**, however
    /// old its state before: a refused write and a writer told, of another
    /// pool, past the state before's slot and let go at the tables' cap.
    /// Of its own pool, `other_writer`.
    ///
    /// Red (one mark for every pool): not judged.
    #[test]
    fn what_was_let_go_of_another_pool_leaves_a_fill_judged() {
        for own in [false, true] {
            for writers in [false, true] {
                let (store, index, spec) = moving_pool(92);
                let mut f = index.follower().unwrap();
                let mut w = store.writer().unwrap();
                warmed(&mut w, &mut f, &spec);
                let told = Told::Before(5);
                moving(&mut w, &mut f, &spec, reserves(1), 31, 900, 3, told);
                let of = if own { spec.key } else { pool_key(93) };
                let one = |slot: u64, of: Address| match writers {
                    true => index.befores.wrote(slot, [9; 8], of),
                    false => index.befores.older(slot, of),
                };
                one(700, of);
                for _ in 0..WAITING {
                    one(901, pool_key(94));
                }
                let judged = index.before(&spec.key, 900, [3; 8]).is_ok();
                assert_eq!(judged, !own, "own {own}, writers {writers}");
            }
        }
    }

    /// **The marks let go of other accounts leave the pools of an old mint
    /// judged**: the mint was last written at slot 10, the state before is
    /// of slot 20, and refusals of other accounts at slots 12 to 19 filled
    /// the table, then the marks. A refusal of the mint itself past its
    /// copy, let go, still gives none.
    ///
    /// Red (a mark of any account counted from the mint's copy):
    /// `other_writer`, for good.
    #[test]
    fn the_marks_let_go_of_others_leave_the_pools_of_an_old_mint_judged() {
        for own in [false, true] {
            let (store, index) = parts_kept(1);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            let spec = VaultsSpec::new(pool_key(96), mint(1), mint(2), [1_000_000, 2_000_000])
                .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
            trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
            trade_vaults(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
            trade_vaults(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 30, Some(3));
            assert!(index.before(&spec.key, 30, [3; 8]).is_ok());
            for n in 0..3 * WAITING {
                index.befores.older(12 + n as u64 % 8, pool_key(1_000 + n));
            }
            assert!(lock(&index.befores.held).older_lost.past >= 12, "marks go");
            if own {
                index.befores.older(25, spec.state.base);
                for _ in 0..WAITING {
                    index.befores.older(25, pool_key(97));
                }
            }
            let judged = index.before(&spec.key, 30, [3; 8]).is_ok();
            assert_eq!(judged, !own, "own {own}");
        }
    }

    /// **The marks of what was let go are bounded**: past [`WAITING`]
    /// addresses the lowest go, and any address may have had one up to the
    /// highest of them.
    ///
    /// Red (those let go forgotten): an address let go has none.
    #[test]
    fn the_marks_let_go_count_for_every_address() {
        let key = |n: usize| pool_key(1_000 + n);
        let mut lost = Lost::default();
        for n in 0..=WAITING {
            lost.add(key(n), 100 + n as u64);
        }
        assert!(lost.of.len() <= WAITING);
        assert!(lost.since(&key(0), 100, 100), "let go");
        let past = lost.past;
        assert!(past >= 100 && !lost.since(&pool_key(1), past + 1, past + 1));
        assert!(!lost.since(&pool_key(1), 1, past + 1), "of any, from there");
        let last = 100 + WAITING as u64;
        let of_it = |slot: u64| lost.since(&key(WAITING), slot, last + 1);
        assert!(of_it(last) && !of_it(last + 1));
    }

    /// Another transaction of `slot`, `cause`, writes `spec`'s base mint
    /// (its supply) and nothing else of the pool.
    fn write_mint(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        slot: u64,
        cause: u8,
    ) {
        supply(w, f, spec, 123_456_789, slot, cause);
    }

    /// [`write_mint`], to a supply of `atoms`.
    fn supply(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        atoms: u64,
        slot: u64,
        cause: u8,
    ) {
        let write = supplied(spec, atoms, slot, cause);
        let role = f.role(&write);
        let put = w.put(write.clone(), role, Origin::Feed);
        f.written(w, &put, &write);
        f.boundary(w);
    }

    /// The write of `spec`'s base mint at a supply of `atoms`.
    fn supplied(spec: &VaultsSpec, atoms: u64, slot: u64, cause: u8) -> dad_ingest::AccountWrite {
        let mut chain = Chain::new();
        spec.put(&mut chain);
        let mut mint_account = account_of(&chain, &spec.state.base);
        let mut data = mint_account.data.to_vec();
        data[36..44].copy_from_slice(&atoms.to_le_bytes());
        mint_account.data = Arc::from(data);
        let mut write = write(spec.state.base, &mint_account, slot);
        write.cause = Some([cause; 8]);
        write
    }

    /// **A mint read live, written in the slot after the trade's
    /// boundary** by another transaction that writes nothing else of the
    /// pool: the live copy kept at the trade's boundary is the one before
    /// that write only if the feed's order within the slot is the chain's,
    /// which is no proof, so no state before is given, whatever the
    /// balances show.
    ///
    /// Red (the lives read as kept at the trade's boundary alone): given.
    #[test]
    fn a_live_mint_written_later_in_the_slot_proves_nothing() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(7), mint(1), mint(2), [1_000_000, 2_000_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade_vaults(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
        trade_vaults(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 30, Some(3));
        trade_vaults(&mut w, &mut f, &spec, [1_003_000, 1_994_000], 30, Some(4));
        let programs = [TOKEN_2022_PROGRAM, TOKEN_PROGRAM];
        let told: Vec<BalanceWrite> = shown(&spec, [1_001_000, 1_998_000], 30)
            .into_iter()
            .zip(programs)
            .map(|(b, token_program)| BalanceWrite { token_program, ..b })
            .collect();
        assert!(index
            .before_shown(&spec.key, 30, [3; 8], &told, &[], &named)
            .is_ok());
        write_mint(&mut w, &mut f, &spec, 30, 5);
        assert_eq!(
            index
                .before_shown(&spec.key, 30, [3; 8], &told, &[], &named)
                .err(),
            Some(NoBefore::LiveWritten),
            "the mint written in the slot, after the trade"
        );
    }

    /// The feed can write a Token-2022 mint before any pool wants it.
    /// A later fill reads that copy, at its original slot, without a node read.
    #[test]
    fn before_reads_the_token_2022_mint_written_before_the_pool() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(8), mint(1), mint(2), [1_000_000, 2_000_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        let base = spec.state.base;
        let mint = dad_testkit::accounts::Mint::token_2022(6)
            .with_fee(100, 100)
            .account();
        let mut chain = Chain::new();
        chain.put(base, mint.clone());
        feed(&mut w, &mut f, &chain, &[base], 10);

        let mut keys = accounts_of(&spec);
        keys.retain(|key| *key != base);
        trade_of(
            &mut w,
            &mut f,
            &spec,
            [1_000_000, 2_000_000],
            20,
            Some(2),
            &keys,
        );
        trade_vaults(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 30, Some(3));
        let before = index.before(&spec.key, 30, [3; 8]).unwrap();
        assert_eq!(before.get(&base), Held::Present(mint));
        assert_eq!(before.published(), 20);

        write_mint(&mut w, &mut f, &spec, 30, 4);
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::LiveWritten),
            "a real write still rules out the proof"
        );
    }

    /// **The same on [`Index::before`] alone**, one trade in the slot and
    /// the mint written after it: a hole older than the balances' proof.
    /// One of a later slot leaves the fill's as it was: a mint's writes are
    /// remembered by slot and transaction.
    ///
    /// Red (the lives read as kept at the trade's boundary alone): given.
    #[test]
    fn before_alone_a_live_mint_written_later_in_the_slot() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(8), mint(1), mint(2), [1_000_000, 2_000_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade_vaults(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
        trade_vaults(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 30, Some(3));
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok());
        write_mint(&mut w, &mut f, &spec, 30, 5);
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::LiveWritten),
            "the mint written in the slot, after the trade"
        );
        trade_vaults(&mut w, &mut f, &spec, [1_003_000, 1_994_000], 40, Some(6));
        assert!(index.before(&spec.key, 40, [6; 8]).is_ok());
        write_mint(&mut w, &mut f, &spec, 41, 7);
        assert!(
            index.before(&spec.key, 40, [6; 8]).is_ok(),
            "written as it was"
        );
        supply(&mut w, &mut f, &spec, 123_456_790, 41, 7);
        assert!(
            index.before(&spec.key, 40, [6; 8]).is_ok(),
            "moved in a later slot"
        );
    }

    /// **A pool whose own trades move a mint of its pair is judged on the
    /// supply each trade found** (it mints or burns a side): the trade of
    /// slot 30 writes the vaults and the mint, and the state before holds
    /// the supply slot 20 left. Another transaction's move of the mint in
    /// the slot, before the trade or after it, gives none.
    ///
    /// Red (the mint kept as the trade left it): `live_written`, always.
    #[test]
    fn a_trade_that_mints_is_judged_on_the_supply_it_found() {
        for other in [None, Some(true), Some(false)] {
            let (store, index, spec) = moving_pool(97);
            // A plain mint's supply is nothing a quote reads.
            let spec = spec.programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            supply(&mut w, &mut f, &spec, 1_000, 21, 8);
            if other == Some(true) {
                supply(&mut w, &mut f, &spec, 1_500, 30, 9);
            }
            // The trade's writes, all of one boundary.
            let mint = supplied(&spec, 2_000, 30, 3);
            let role = f.role(&mint);
            let put = w.put(mint.clone(), role, Origin::Feed);
            f.written(&mut w, &put, &mint);
            moving(&mut w, &mut f, &spec, reserves(1), 31, 30, 3, Told::Never);
            if other == Some(false) {
                supply(&mut w, &mut f, &spec, 2_500, 30, 9);
            }
            supply(&mut w, &mut f, &spec, 3_000, 31, 9);
            let before = index.before(&spec.key, 30, [3; 8]);
            if other.is_some() {
                assert_eq!(before.err(), Some(NoBefore::LiveWritten), "{other:?}");
                continue;
            }
            let Held::Present(mint) = before.unwrap().get(&spec.state.base) else {
                panic!("the mint is held");
            };
            assert_eq!(mint.data[36..44], 1_000u64.to_le_bytes());
        }
    }

    fn kept(slot: u64, bytes: u64) -> Kept {
        Kept {
            pair: 0,
            at: (slot, Some([1; 8])),
            index: None,
            recalled: false,
            prev: None,
            prev_at: None,
            lives: Vec::new(),
            found: Vec::new(),
            clock: None,
            covered: 0,
            holes: 0,
            unverified: Vec::new(),
            moved: None,
            bytes,
        }
    }

    /// Past the bound, and past the slots kept, the oldest go first, each
    /// counted, and what is held stays within the bound.
    #[test]
    fn past_the_bound_or_the_slots_the_oldest_go_first() {
        let mut b = Befores::new(None);
        b.bound = 1_000;
        for n in 0..10u8 {
            b.push(Address::new_from_array([n; 32]), kept(10, 300), 10);
        }
        let s = b.stats();
        assert_eq!((s.held, s.bytes, s.kept, s.evicted), (3, 900, 10, 7));
        let gone = lock(&b.held);
        assert!(!gone.by_pool.contains_key(&Address::new_from_array([6; 32])));
        assert!(gone.by_pool.contains_key(&Address::new_from_array([7; 32])));
        drop(gone);
        b.push(
            Address::new_from_array([0xAA; 32]),
            kept(10 + BEFORE_SLOTS + 1, 10),
            10 + BEFORE_SLOTS + 1,
        );
        let s = b.stats();
        assert_eq!((s.held, s.bytes, s.evicted), (1, 10, 10), "the aged went");
    }

    /// **What is let go is dropped by the next look, not by the writer**:
    /// it waits in the pile, up to a sixteenth of the bound in bytes;
    /// past that the writer drops it itself. A look empties the pile.
    #[test]
    fn what_is_let_go_waits_in_the_pile_for_the_next_look() {
        let mut b = Befores::new(None);
        b.bound = 1_600;
        for n in 0..34u8 {
            b.push(Address::new_from_array([n; 32]), kept(10, 50), 10);
        }
        assert_eq!(b.stats().evicted, 2);
        let piled = |b: &Befores| {
            let pile = lock(&b.pile);
            (pile.0.len(), pile.1)
        };
        assert_eq!(piled(&b), (2, 100), "let go, not dropped");
        b.push(Address::new_from_array([0xAA; 32]), kept(10, 50), 10);
        assert_eq!(b.stats().evicted, 3);
        assert_eq!(piled(&b), (2, 100), "past the pile's bound, dropped");
        b.let_go();
        assert_eq!(piled(&b), (0, 0), "a look drops the pile");
    }

    /// **A state before is counted at what it alone holds**: rewriting the
    /// pool with the same bytes keeps the store's allocation shared with
    /// the state after. Changing the fee leaves the old pool bytes and
    /// the address of the moved account to count.
    #[test]
    fn a_state_before_is_counted_at_what_it_alone_holds() {
        let kept = |fee: Option<u16>| {
            let (store, index) = parts_kept(1);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            let spec = VaultsSpec::new(pool_key(4), mint(1), mint(2), [1_000_000, 2_000_000]);
            trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
            let before = index.befores().bytes;
            let mut keys = vec![spec.state.base_vault, spec.state.quote_vault];
            if fee.is_some() {
                keys.push(spec.key);
            }
            let after = fee.map_or(spec, |bps| spec.fee(bps));
            trade_of(
                &mut w,
                &mut f,
                &after,
                [1_001_000, 1_998_000],
                11,
                Some(2),
                &keys,
            );
            index.befores().bytes - before
        };
        let pool_len = dad_testkit::vaults::LEN as u64;
        let vaults_only = kept(None);
        assert_eq!(kept(Some(30)), vaults_only, "same allocation");
        assert_eq!(kept(Some(31)), vaults_only + pool_len + 32, "moved pool");
    }

    /// **An account the state reads live, written in the fill's slot**:
    /// the live copy kept is the slot's, not the one the transaction found,
    /// and no state before is given. A pool of a Token-2022 coin reads its
    /// mint live; a trade that writes the mint in its slot is refused
    /// `live_written`, the next that does not is proven.
    #[test]
    fn a_live_account_written_in_the_slot_proves_nothing() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(5), mint(1), mint(2), [1_000_000, 2_000_000]).programs(
            dad_token::address::TOKEN_2022_PROGRAM,
            dad_token::address::TOKEN_PROGRAM,
        );
        let vaults = [spec.state.base_vault, spec.state.quote_vault];
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade_of(
            &mut w,
            &mut f,
            &spec,
            [1_001_000, 1_998_000],
            20,
            Some(2),
            &vaults,
        );
        // The mint moved in the slot of the next trade, by the trade.
        write_mint(&mut w, &mut f, &spec, 30, 3);
        trade_vaults(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 30, Some(3));
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::LiveWritten)
        );
        trade_of(
            &mut w,
            &mut f,
            &spec,
            [1_003_000, 1_994_000],
            40,
            Some(4),
            &vaults,
        );
        let before = index.before(&spec.key, 40, [4; 8]).expect("proven");
        assert_eq!(before.published(), 30);
    }

    /// **An account the state reads live, written as it was**, by the trade
    /// or by another transaction of its slot or of a later one, leaves the
    /// state before proven: a program's call that takes its config writable
    /// and does not change it writes it at every trade. One whose bytes
    /// moved proves nothing, whoever wrote it as it was since.
    ///
    /// Red (every write of a live account taken as a move): `live_written`.
    #[test]
    fn a_live_account_written_as_it_was_moves_nothing() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(6), mint(1), mint(2), [1_000_000, 2_000_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        let vaults = [spec.state.base_vault, spec.state.quote_vault];
        let with_mint = [vaults[0], vaults[1], spec.state.base];
        let mint_alone = [spec.state.base];
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade_vaults(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
        let r = [1_002_000, 1_996_000];
        trade_of(&mut w, &mut f, &spec, r, 30, Some(3), &with_mint);
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok(), "by the trade");
        trade_of(&mut w, &mut f, &spec, r, 30, Some(4), &mint_alone);
        trade_of(&mut w, &mut f, &spec, r, 31, Some(5), &mint_alone);
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok(), "since");
        // Moved in the slot of the next trade, then written as it was.
        write_mint(&mut w, &mut f, &spec, 40, 6);
        write_mint(&mut w, &mut f, &spec, 40, 7);
        trade_vaults(&mut w, &mut f, &spec, [1_003_000, 1_994_000], 40, Some(8));
        assert_eq!(
            index.before(&spec.key, 40, [8; 8]).err(),
            Some(NoBefore::LiveWritten)
        );
    }

    /// A pool not of those kept is never kept; one in `every` is, by its
    /// address.
    #[test]
    fn one_pool_in_every_is_kept_by_its_address() {
        let (store, index) = parts_kept(0);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(3), mint(1), mint(2), [1_000_000, 2_000_000]);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 11, Some(2));
        assert_eq!(
            index.before(&spec.key, 11, [2; 8]).err(),
            Some(NoBefore::NotKept)
        );
        assert_eq!(index.befores().kept, 0);
        let kept = (0..64).filter(|n| {
            index.keep_befores(4);
            index.keeps_before(&pool_key(*n))
        });
        let n = kept.count();
        assert!((4..=28).contains(&n), "{n} of 64 at one in 4");
    }

    /// **The slot a chain of publishes starts on is named**: the second
    /// trade of a slot, whose state before is the first's publish, names
    /// as where its state was published the earlier slot the first was on,
    /// which the caller holds to the chain's own (the state holds what
    /// that slot's publish held of every account the slot's trades did not
    /// write), on the order of the slot as on the balances shown.
    ///
    /// Red (the state before's own slot named): 31 for both.
    #[test]
    fn the_slot_a_chain_starts_on_is_named() {
        let (store, index, spec) = moving_pool(61);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            31,
            4,
            Told::Before(1),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(3),
            33,
            31,
            5,
            Told::Before(2),
        );
        let first = index.before(&spec.key, 31, [4; 8]).unwrap();
        assert_eq!(first.published(), 30);
        let second = index.before(&spec.key, 31, [5; 8]).unwrap();
        assert_eq!(second.published(), 30, "the slot the chain starts on");
        drop((f, w));
        // The vaults alone, proven by the balances shown.
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(62), mint(1), mint(2), [1_000_000, 2_000_000]);
        let r = [
            [1_000_000, 2_000_000],
            [1_001_000, 1_998_000],
            [1_002_000, 1_996_000],
            [1_003_000, 1_994_000],
        ];
        trade(&mut w, &mut f, &spec, r[0], 10, Some(1));
        trade(&mut w, &mut f, &spec, r[1], 20, Some(2));
        trade_vaults(&mut w, &mut f, &spec, r[2], 31, Some(3));
        trade_vaults(&mut w, &mut f, &spec, r[3], 31, Some(4));
        let got = index
            .before_shown(&spec.key, 31, [4; 8], &shown(&spec, r[2], 31), &[], &named)
            .expect("proven by its balances");
        assert_eq!(got.published(), 20, "the slot the chain starts on");
    }

    /// **A hole in the feed since the state before proves nothing**: a gap
    /// the feed tells between two trades of a slot whose order their
    /// places prove, or between a trade and its state before of an earlier
    /// slot, may have lost a write of the pool, and nothing of the chain
    /// shows it: `other_writer`, the trade before the hole too, as a hole
    /// told after a boundary can start below its slot; one whose state
    /// before came after it, judged.
    ///
    /// Red (the hole not read): judged, both.
    #[test]
    fn a_hole_in_the_feed_since_the_state_before_proves_nothing() {
        let gap = |w: &mut dad_ingest::Writer<'_>, resume: u64| {
            w.gap(&dad_ingest::Gap {
                last: resume - 1,
                resume,
                cause: dad_ingest::GapCause::Detached,
            });
        };
        // Between two trades of the slot.
        let (store, index, spec) = moving_pool(64);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        gap(&mut w, 30);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::Before(7),
        );
        assert_eq!(store.coverage().covered_since, 30);
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter),
            "before it, the hole told after"
        );
        assert_eq!(
            index.before(&spec.key, 30, [4; 8]).err(),
            Some(NoBefore::OtherWriter),
            "a hole in the slot, between the two"
        );
        drop((f, w));
        // Between the state before, of slot 20, and the one trade of 30.
        let (store, index, spec) = moving_pool(65);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        gap(&mut w, 25);
        trade(&mut w, &mut f, &spec, reserves(1), 30, Some(3));
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter),
            "a hole since the state before"
        );
        trade(&mut w, &mut f, &spec, reserves(2), 40, Some(4));
        assert!(index.before(&spec.key, 40, [4; 8]).is_ok(), "after it");
    }

    /// **A state before holding an account a hole's repair had not read
    /// again proves nothing**: after a start (a snapshot loaded, a hole to
    /// the feed's first write), a write of another account the pool reads
    /// publishes it again, by a transaction past the hole, with vaults as
    /// the snapshot held them; a trade of the pool then is `other_writer`
    /// while the repair runs, and judged once it has read past the hole.
    ///
    /// Red (only the publish's slot read against the hole): judged on the
    /// snapshot's vaults.
    #[test]
    fn an_account_the_repair_did_not_read_again_proves_nothing() {
        for repaired in [false, true] {
            let (store, index, spec) = moving_pool(66);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            w.gap(&dad_ingest::Gap {
                last: 24,
                resume: 25,
                cause: dad_ingest::GapCause::Started,
            });
            if repaired {
                w.repaired(25);
            }
            // The pool's own account alone, its fee moved, by transaction
            // 3 past the hole: the vaults stay those of slot 20.
            let mut fee = spec;
            fee.state.fee_bps += 1;
            trade_of(
                &mut w,
                &mut f,
                &fee,
                spec.reserves,
                30,
                Some(3),
                &[spec.key],
            );
            trade_vaults(&mut w, &mut f, &fee, reserves(1), 40, Some(4));
            let got = index.before(&spec.key, 40, [4; 8]);
            match repaired {
                false => assert_eq!(got.err(), Some(NoBefore::OtherWriter)),
                true => assert_eq!(got.map(|b| b.published()).ok(), Some(30)),
            }
        }
    }

    /// **Two boundaries of one transaction, one after the other, are one
    /// link of the chain**: trades whose writes come before their
    /// transaction, which carries its vaults' balances (as every swap's
    /// does) and, where one of them moved a vault whose write did not come,
    /// publishes the pool again at its own boundary, at the same place, are
    /// judged, as is one whose balances moved nothing; where the writes of
    /// another transaction come between a trade's writes and its
    /// transaction, or two transactions are told at one place,
    /// `other_writer`.
    ///
    /// Red (an equal place never a link): `other_writer` for the first.
    #[test]
    fn a_place_told_after_with_its_balances_is_judged() {
        let other = Some(NoBefore::OtherWriter);
        let trades = |w: &mut dad_ingest::Writer<'_>, f: &mut IndexFollower, spec: &VaultsSpec| {
            (0..2u8)
                .map(|n| {
                    let mut s = *spec;
                    s.state.fee_bps = 31 + u16::from(n);
                    s.reserves = reserves(u64::from(n) + 1);
                    let keys = [s.key, s.state.base_vault];
                    trade_of(w, f, &s, s.reserves, 30, Some(3 + n), &keys);
                    let at = 5 + u32::from(n);
                    let b = balances(spec, reserves(u64::from(n)), s.reserves, 30, at);
                    (3 + n, at, b, keys.to_vec())
                })
                .collect::<Vec<_>>()
        };
        let places = |index: &Index, spec: &VaultsSpec| -> Vec<Option<u32>> {
            lock(&index.befores.held)
                .by_pool
                .get(&spec.key)
                .unwrap()
                .iter()
                .filter(|k| k.at.0 == 30)
                .map(|k| k.index)
                .collect()
        };
        // Each trade's writes, then its transaction.
        let once: &[Option<u32>] = &[Some(5), Some(6)];
        let twice: &[Option<u32>] = &[Some(5), Some(5), Some(6), Some(6)];
        for (n, written, want) in [(60, 2, twice), (68, 3, once)] {
            let (store, index, spec) = moving_pool(n);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            for n in 0..2u8 {
                let mut s = spec;
                s.state.fee_bps = 31 + u16::from(n);
                s.reserves = reserves(u64::from(n) + 1);
                let keys = [s.key, s.state.base_vault, s.state.quote_vault];
                trade_of(
                    &mut w,
                    &mut f,
                    &s,
                    s.reserves,
                    30,
                    Some(3 + n),
                    &keys[..written],
                );
                let at = 5 + u32::from(n);
                let b = balances(&spec, reserves(u64::from(n)), s.reserves, 30, at);
                seen_tx_with(&mut w, &mut f, 30, 3 + n, at, b, keys.to_vec());
                f.boundary(&mut w);
            }
            assert_eq!(places(&index, &spec), want);
            for n in 0..2u8 {
                let told = shown_at(&spec, reserves(u64::from(n)), 30, 5 + u32::from(n));
                let got = index.before_shown(&spec.key, 30, [3 + n; 8], &told, &[], &named);
                assert!(got.is_ok(), "{n}: {:?}", got.err());
            }
        }
        // The writes of both, then their transactions: the first's told
        // after the second's writes.
        let (store, index, spec) = moving_pool(66);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        for (cause, at, b, keys) in trades(&mut w, &mut f, &spec) {
            seen_tx_with(&mut w, &mut f, 30, cause, at, b, keys);
            f.boundary(&mut w);
        }
        assert_eq!(places(&index, &spec), [Some(5), Some(6), Some(5), Some(6)]);
        for n in 0..2u8 {
            let told = shown_at(&spec, reserves(u64::from(n)), 30, 5 + u32::from(n));
            assert_eq!(
                index
                    .before_shown(&spec.key, 30, [3 + n; 8], &told, &[], &named)
                    .err(),
                other,
                "{n}: another transaction's writes between"
            );
        }
        drop((f, w));
        // Two transactions told at one place.
        let (store, index, spec) = moving_pool(67);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::Before(5),
        );
        for sig in [[3; 8], [4; 8]] {
            assert_eq!(index.before(&spec.key, 30, sig).err(), other, "one place");
        }
    }

    /// **Full tables are counted at what they take**: publishes that wait,
    /// writes refused as older and writes of shared accounts, three times
    /// [`WAITING`] of each, the
    /// signatures churned through the map (each a new one, a third told),
    /// are counted at the bytes the tables' room takes, which is no less
    /// than their entries' and within the part's bound.
    ///
    /// Red (an entry counted at 64 bytes, as the shape before was): the
    /// part's bytes are not the tables'.
    #[test]
    fn full_tables_are_counted_at_what_they_take() {
        use std::mem::size_of;
        let (_, index) = parts_kept(1);
        let befores = &index.befores;
        for n in 0..3 * WAITING as u64 {
            let cause = n.to_le_bytes();
            let mut k = kept(30, 1);
            k.at = (30, Some(cause));
            befores.push(Address::new_from_array([n as u8; 32]), k, 30);
            // A third of those published told, and as many of others.
            match n % 3 {
                0 => befores.indexed(30, cause, n as u32),
                _ => befores.indexed(30, (!n).to_le_bytes(), n as u32),
            }
            befores.older(30, Address::new_from_array([7; 32]));
            befores.shared_wrote(30, Some(cause), 7);
        }
        let held = lock(&befores.held);
        let (ledger, _) = befores.counted.as_ref().unwrap();
        let part = ledger.report().part(BEFORE_WAITS.name).copied().unwrap();
        let entries =
            held.waiting_order.len() + held.older.len() + held.shared.len() + held.places.len();
        assert_eq!(entries, 4 * WAITING, "full");
        assert_eq!(
            (part.entries, part.bytes),
            (entries as u64, waits_bytes(&held))
        );
        let floor = held.waiting_order.len() * size_of::<(u64, [u8; 8], Address)>()
            + held.older.len() * size_of::<(u64, Address)>()
            + held.shared.len() * size_of::<(u64, SharedWrite)>()
            + held.waiting.len() * size_of::<([u8; 8], u64)>();
        let Bytes::Bytes(bound) = BEFORE_WAITS.bound else {
            panic!("a bound in bytes");
        };
        eprintln!("{} bytes counted, {floor} held, {bound} bound", part.bytes);
        assert!(part.bytes >= floor as u64 && part.bytes <= bound);
    }

    /// **A publish lets go the writers told of its slot, its transaction and
    /// its pool, and no other**, as a list read whole at each publish would:
    /// told once, twice, by pools whose addresses start alike, let go at
    /// their age and past [`WAITING`]. What the publishes look up counts
    /// the list's entries, and the tables stay within their part's bound.
    ///
    /// Red (an entry let go at its age left counted, or a publish that
    /// lets go the pools that start alike): the counts, or the list.
    #[test]
    fn a_publish_lets_go_the_writers_told_of_it_alone() {
        let (_, index) = parts_kept(1);
        let befores = &index.befores;
        let pool = |n: u64| {
            let mut key = [5; 32];
            key[31] = (n % 3) as u8;
            key[0] = (n % 2) as u8;
            Address::new_from_array(key)
        };
        let mut list: VecDeque<(u64, ([u8; 8], Address))> = VecDeque::new();
        let mut let_go = 0;
        // Few signatures, so that they meet; then as many as the table
        // holds and more; then a slot past the age of all.
        let steps = (0..3_000u64).map(|n| (30 + n / 40, n * 7 % 11, n));
        let full = (0..2 * WAITING as u64).map(|n| (120, n, n));
        let late = (0..20u64).map(|n| (120 + BEFORE_SLOTS + 1, n, n));
        for (slot, cause, n) in steps.chain(full).chain(late) {
            let (cause, key) = (cause.to_le_bytes(), pool(n * 13 % 17));
            befores.wrote(slot, cause, key);
            remember(&mut list, slot, (cause, key), |_, _| {});
            if n % 3 == 0 {
                // Its own publish, or one of a pool that starts alike.
                let key = pool(n * 13 % 17 + n % 2 * 2);
                let mut k = kept(slot, 1);
                k.at = (slot, Some(cause));
                befores.push(key, k, slot);
                let was = list.len();
                list.retain(|e| *e != (slot, (cause, key)));
                let_go += was - list.len();
                // The next of this transaction is told anew.
                lock(&befores.held).by_pool.clear();
            }
            let held = lock(&befores.held);
            assert!(held.writers == list, "step {n} at {slot}");
            if n % 97 == 0 {
                let mut counts: HashMap<WriterTold, u32> = HashMap::new();
                for (at, (cause, pool)) in &list {
                    *counts.entry(told(*at, *cause, pool)).or_default() += 1;
                }
                assert_eq!(held.told, counts, "step {n} at {slot}");
                let Bytes::Bytes(bound) = BEFORE_WAITS.bound else {
                    panic!("a bound in bytes");
                };
                assert!(waits_bytes(&held) <= bound);
            }
        }
        assert!(let_go > 1_000, "{let_go} let go by a publish");
        assert!(list.len() < 40, "the old ones let go at their age");
    }

    /// **A transaction told as taking the pool's account writable, whose
    /// write never came, proves nothing**: between two trades of a slot
    /// whose places prove their order, or before the one trade of a slot,
    /// `other_writer`; one that failed (it writes nothing of the pool) or
    /// took the pool read-only, judged. A trade told after its writes is
    /// not remembered: its publish is kept already.
    ///
    /// Red (those told not remembered): judged, both.
    #[test]
    fn a_writer_told_whose_write_never_came_proves_nothing() {
        let other = Some(NoBefore::OtherWriter);
        let told = |w: &mut dad_ingest::Writer<'_>,
                    f: &mut IndexFollower,
                    spec: &VaultsSpec,
                    index: u32,
                    ok: bool,
                    writable: bool| {
            let tx = dad_ingest::TxSeen {
                signature: [9; 64],
                slot: 30,
                index,
                ok,
                keys: vec![spec.key],
                writable: vec![writable],
                signers: None,
                instructions: Vec::new(),
                balances: Vec::new(),
            };
            Follower::transaction(f, w, &tx);
            f.boundary(w);
        };
        // Between two trades of the slot.
        let (store, index, spec) = moving_pool(70);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        told(&mut w, &mut f, &spec, 6, true, true);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::Before(7),
        );
        assert_eq!(
            index.before(&spec.key, 30, [4; 8]).err(),
            other,
            "transaction 6 wrote the pool, unseen"
        );
        drop((f, w));
        // Before the one trade of the slot; failed, or read-only.
        for (ok, writable, judged) in [
            (true, true, false),
            (false, true, true),
            (true, false, true),
        ] {
            let (store, index, spec) = moving_pool(71);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            told(&mut w, &mut f, &spec, 3, ok, writable);
            moving(
                &mut w,
                &mut f,
                &spec,
                reserves(1),
                31,
                30,
                3,
                Told::Before(5),
            );
            let got = index.before(&spec.key, 30, [3; 8]).err();
            assert_eq!(
                got.is_none(),
                judged,
                "ok {ok}, writable {writable}: {got:?}"
            );
            if !judged {
                assert_eq!(got, other);
            }
        }
        // A trade told after its writes, its pool writable.
        let (store, index, spec) = moving_pool(72);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        let keys = [spec.key, spec.state.base_vault, spec.state.quote_vault];
        trade_of(&mut w, &mut f, &spec, reserves(1), 30, Some(3), &keys);
        seen_tx_with(&mut w, &mut f, 30, 3, 5, Vec::new(), keys.to_vec());
        f.boundary(&mut w);
        assert!(lock(&index.befores.held).writers.is_empty(), "kept already");
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok());
    }

    /// **Only the refused writes of what a kept pool reads are
    /// remembered**: a write refused as older of a kept pool's vault is,
    /// one of a vault of a pool not kept is not, and fills no table.
    ///
    /// Red (every refused write remembered): both vaults remembered.
    #[test]
    fn only_the_refused_writes_of_what_a_kept_pool_reads_are_remembered() {
        let (store, index) = parts_kept(2);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec =
            |n: usize| VaultsSpec::new(pool_key(n), mint(1), mint(2), [1_000_000, 2_000_000]);
        let kept = (80..)
            .map(spec)
            .find(|s| index.keeps_before(&s.key))
            .unwrap();
        let other = (80..)
            .map(spec)
            .find(|s| !index.keeps_before(&s.key))
            .unwrap();
        for s in [&kept, &other] {
            trade(&mut w, &mut f, s, [1_000_000, 2_000_000], 32, Some(1));
        }
        for s in [&kept, &other] {
            trade_of(
                &mut w,
                &mut f,
                s,
                [1_001_000, 1_998_000],
                31,
                Some(2),
                &[s.state.base_vault],
            );
        }
        let older: Vec<Address> = lock(&index.befores.held)
            .older
            .iter()
            .map(|(_, key)| *key)
            .collect();
        assert_eq!(older, vec![kept.state.base_vault]);
    }

    /// **A slot whose refusals or writers told were let go proves no
    /// order**: a write of the slot refused as older of an account the
    /// state holds other than the pool's own (its vault), or a writer of
    /// the pool told whose write never came, gives `other_writer`; once
    /// [`WAITING`] more of a later slot let it go, still.
    ///
    /// Red, each: the refusal of a vault not read; the highest slot let
    /// go not read (either table), or not raised.
    #[test]
    fn a_slot_whose_refusals_or_writers_were_let_go_proves_no_order() {
        let other = Some(NoBefore::OtherWriter);
        for writers in [false, true] {
            let (store, index, spec) = moving_pool(73);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            moving(
                &mut w,
                &mut f,
                &spec,
                reserves(1),
                31,
                30,
                3,
                Told::Before(5),
            );
            moving(
                &mut w,
                &mut f,
                &spec,
                reserves(2),
                32,
                30,
                4,
                Told::Before(7),
            );
            assert!(index.before(&spec.key, 30, [4; 8]).is_ok());
            let befores = &index.befores;
            let one = |slot: u64| match writers {
                true => befores.wrote(slot, [9; 8], spec.key),
                false => befores.older(slot, spec.state.base_vault),
            };
            one(30);
            assert_eq!(
                index.before(&spec.key, 30, [4; 8]).err(),
                other,
                "{writers}"
            );
            for _ in 0..WAITING {
                one(31);
            }
            let held = lock(&befores.held);
            let (lost, key) = match writers {
                true => (&held.writers_lost, &spec.key),
                false => (&held.older_lost, &spec.state.base_vault),
            };
            assert_eq!(lost.of.get(key), Some(&30), "{writers}: the slot let go");
            drop(held);
            assert_eq!(
                index.before(&spec.key, 30, [4; 8]).err(),
                other,
                "{writers}: let go"
            );
        }
    }

    /// **Balances that are not the vaults' prove no order**: on the order
    /// of a slot, a balance before of the right amount but of another
    /// slot, token program, mint or owner gives `other_writer`, where the
    /// vaults' own give the state before.
    ///
    /// Red, each on its own: the balance's slot, token program, mint,
    /// owner not compared.
    #[test]
    fn balances_that_are_not_the_vaults_prove_no_order() {
        let (store, index, spec) = moving_pool(75);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::Before(6),
        );
        let shown_of = |told: &[BalanceWrite]| {
            index
                .before_shown(&spec.key, 30, [4; 8], told, &[], &named)
                .err()
        };
        assert_eq!(shown_of(&shown_at(&spec, reserves(1), 30, 6)), None);
        // Its slot, token program, mint, owner.
        let lies: [fn(&mut BalanceWrite); 4] = [
            |b| b.slot = 31,
            |b| b.token_program = TOKEN_2022_PROGRAM,
            |b| b.mint = mint(9),
            |b| b.wallet = pool_key(9),
        ];
        for (n, lie) in lies.into_iter().enumerate() {
            let mut told = shown_at(&spec, reserves(1), 30, 6);
            lie(&mut told[1]);
            assert_eq!(shown_of(&told), Some(NoBefore::OtherWriter), "lie {n}");
        }
    }

    /// **A place is given to the publishes of its transaction's slot,
    /// once**: a signature told at a place in another slot (a fork's)
    /// leaves the place of its publish of this slot unknown, and the
    /// slot's other trade `other_writer`; a transaction whose writes come
    /// again after it was told keeps its first place where told again.
    /// The slot a signature last waited at is not compared when it is
    /// told: each publish's own moment is, which this holds.
    ///
    /// Red (any publish of the signature given the place, or given it
    /// again): judged; the first place moved.
    #[test]
    fn a_place_is_given_to_its_own_slots_publishes_once() {
        let (store, index, spec) = moving_pool(74);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(&mut w, &mut f, &spec, reserves(1), 31, 30, 3, Told::Never);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            4,
            Told::Before(7),
        );
        let other = Some(NoBefore::OtherWriter);
        assert_eq!(
            index.before(&spec.key, 30, [4; 8]).err(),
            other,
            "never told"
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(3),
            33,
            31,
            3,
            Told::After(1),
        );
        assert_eq!(
            index.before(&spec.key, 30, [4; 8]).err(),
            other,
            "told in another slot"
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(4),
            34,
            40,
            5,
            Told::After(2),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(5),
            35,
            40,
            5,
            Told::After(9),
        );
        let places: Vec<_> = lock(&index.befores.held)
            .by_pool
            .get(&spec.key)
            .unwrap()
            .iter()
            .filter(|k| k.at.0 == 40)
            .map(|k| k.index)
            .collect();
        assert_eq!(places, [Some(2), Some(9)], "the first place kept");
    }

    /// **The transaction `cause` at `slot`, at `index`, told as taking the
    /// pool's account writable**, its write never come.
    fn told_writable(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        slot: u64,
        cause: u8,
        index: u32,
    ) {
        let tx = dad_ingest::TxSeen {
            signature: [cause; 64],
            slot,
            index,
            ok: true,
            keys: vec![spec.key],
            writable: vec![true],
            signers: None,
            instructions: Vec::new(),
            balances: Vec::new(),
        };
        Follower::transaction(f, w, &tx);
        f.boundary(w);
    }

    /// **A writer told since the state before proves nothing**: a
    /// transaction told as taking the pool's account writable, whose write
    /// never came, in a slot between the state before's and the fill's,
    /// or in the state before's own slot after its publish, gives
    /// `other_writer` to the one trade of the fill's slot; one whose
    /// publish came, judged.
    ///
    /// Let go at the cap, still `other_writer`.
    ///
    /// Red, each: the writers of the fill's slot alone read, or the
    /// state before's slot left out, or those let go read from the
    /// fill's slot alone: judged.
    #[test]
    fn a_writer_told_since_the_state_before_proves_nothing() {
        for (slot, place) in [(25, 3), (20, 7)] {
            let (store, index, spec) = moving_pool(90);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            warmed(&mut w, &mut f, &spec);
            told_writable(&mut w, &mut f, &spec, slot, 9, place);
            moving(
                &mut w,
                &mut f,
                &spec,
                reserves(1),
                31,
                30,
                3,
                Told::Before(5),
            );
            assert_eq!(
                index.before(&spec.key, 30, [3; 8]).err(),
                Some(NoBefore::OtherWriter),
                "transaction 9 wrote the pool at {slot}, unseen"
            );
            // Let go at the cap by writers of a later slot: still.
            for _ in 0..WAITING {
                index.befores.wrote(31, [10; 8], spec.key);
            }
            let lost = lock(&index.befores.held)
                .writers_lost
                .of
                .get(&spec.key)
                .copied();
            assert_eq!(lost, Some(slot));
            assert_eq!(
                index.before(&spec.key, 30, [3; 8]).err(),
                Some(NoBefore::OtherWriter),
                "the writer at {slot} let go"
            );
        }
        let (store, index, spec) = moving_pool(90);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        // Told at 25 before its writes, which came: published.
        let keys = [spec.key, spec.state.base_vault, spec.state.quote_vault];
        seen_tx_with(&mut w, &mut f, 25, 9, 3, Vec::new(), keys.to_vec());
        trade_of(&mut w, &mut f, &spec, reserves(1), 25, Some(9), &keys);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            3,
            Told::Before(5),
        );
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok(), "published");
    }

    /// **A hole told after the fill's boundary, from below its slot,
    /// proves nothing**: a queue cut drops what the feed pushed after the
    /// trade's writes, and says so later: what it lost of the fill's slot
    /// may be before the trade, `other_writer`.
    ///
    /// Red (the hole read as the fill's boundary knew it alone): judged.
    #[test]
    fn a_hole_told_after_the_fill_from_below_its_slot_proves_nothing() {
        let (store, index, spec) = moving_pool(91);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok());
        w.gap(&dad_ingest::Gap {
            last: 29,
            resume: 31,
            cause: dad_ingest::GapCause::Overflow,
        });
        f.boundary(&mut w);
        assert_eq!(store.coverage().covered_since, 31);
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter),
            "what the cut dropped of slot 30 may be before the trade"
        );
    }

    /// The writes of `keys` of `spec` with `reserves` at `slot` by the
    /// transaction `cause`, numbered in session 1 from `seq` on, then
    /// their boundary: a write numbered below one held of its slot is
    /// refused as older.
    #[allow(clippy::too_many_arguments)]
    fn trade_numbered(
        w: &mut dad_ingest::Writer<'_>,
        f: &mut IndexFollower,
        spec: &VaultsSpec,
        reserves: [u64; 2],
        slot: u64,
        cause: u8,
        keys: &[Address],
        seq: u64,
    ) {
        let mut chain = Chain::new();
        VaultsSpec { reserves, ..*spec }.put(&mut chain);
        w.slot(&SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        });
        for (n, &key) in keys.iter().enumerate() {
            let mut write = write(key, &account_of(&chain, &key), slot);
            write.cause = Some([cause; 8]);
            write.order = dad_ingest::WriteOrder::new(1, seq + n as u64).unwrap();
            let role = f.role(&write);
            let put = w.put(write.clone(), role, Origin::Feed);
            f.written(w, &put, &write);
        }
        f.boundary(w);
    }

    /// **A write of the slot refused as older proves nothing on one
    /// trade**: the one trade of a slot, and a write of its vault in the
    /// slot refused as older than the trade's (another transaction's,
    /// before it in the chain, not told: a transfer into the vault names
    /// no program followed), `other_writer`. On two trades of the vaults
    /// alone, the balances shown prove the refused vault: judged on them,
    /// `other_writer` without them.
    ///
    /// Red: judged, the refusals read on the order of the slot alone;
    /// refused, the vaults the balances prove not set aside.
    #[test]
    fn a_refused_write_of_the_slot_proves_nothing_on_one_trade() {
        let (store, index, spec) = moving_pool(92);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        let vaults = [spec.state.base_vault, spec.state.quote_vault];
        trade_numbered(&mut w, &mut f, &spec, reserves(2), 30, 4, &vaults, 20);
        assert!(index.before(&spec.key, 30, [4; 8]).is_ok());
        assert!(lock(&index.befores.held).older.is_empty());
        trade_numbered(&mut w, &mut f, &spec, reserves(1), 30, 3, &vaults[..1], 10);
        assert_eq!(
            lock(&index.befores.held)
                .older
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            vec![(30, spec.state.base_vault)],
            "refused as older"
        );
        assert_eq!(
            index.before(&spec.key, 30, [4; 8]).err(),
            Some(NoBefore::OtherWriter),
            "a write of the slot the store could not order"
        );
        drop((f, w));
        let (store, index, spec) = moving_pool(97);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        trade_numbered(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            30,
            3,
            &vaults_of(&spec),
            20,
        );
        trade_numbered(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            30,
            4,
            &vaults_of(&spec),
            30,
        );
        trade_numbered(
            &mut w,
            &mut f,
            &spec,
            reserves(0),
            30,
            5,
            &vaults_of(&spec)[..1],
            10,
        );
        assert_eq!(lock(&index.befores.held).older.len(), 1, "refused as older");
        let told = shown(&spec, reserves(1), 30);
        let got = index.before_shown(&spec.key, 30, [4; 8], &told, &[], &named);
        assert!(got.is_ok(), "proven by its balances: {:?}", got.err());
        assert_eq!(
            index.before(&spec.key, 30, [4; 8]).err(),
            Some(NoBefore::OtherWriter),
            "without them"
        );
    }

    /// `spec`'s two vaults.
    fn vaults_of(spec: &VaultsSpec) -> [Address; 2] {
        [spec.state.base_vault, spec.state.quote_vault]
    }

    /// **A refused write of a live mint is remembered**: a write of the
    /// slot of a mint the state reads live, refused as older than one
    /// held, gives `other_writer`, even where the mint's cell, forgotten
    /// and read again from a node behind the slot, holds a write older
    /// than the one refused.
    ///
    /// Red (the refused writes of a live account not remembered): judged.
    #[test]
    fn a_refused_write_of_a_live_mint_is_remembered() {
        let (store, index) = parts_kept(1);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        let spec = VaultsSpec::new(pool_key(98), mint(1), mint(2), [1_000_000, 2_000_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        trade_vaults(&mut w, &mut f, &spec, [1_001_000, 1_998_000], 20, Some(2));
        trade_vaults(&mut w, &mut f, &spec, [1_002_000, 1_996_000], 30, Some(3));
        assert!(index.before(&spec.key, 30, [3; 8]).is_ok());
        write_mint(&mut w, &mut f, &spec, 31, 7);
        write_mint(&mut w, &mut f, &spec, 30, 8);
        assert!(
            lock(&index.befores.held)
                .older
                .iter()
                .any(|(at, key)| (*at, *key) == (30, spec.state.base)),
            "refused as older"
        );
        // Forgotten, and read again from a node behind the slot.
        let held = lock(&index.befores.held);
        let kept = held
            .by_pool
            .get(&spec.key)
            .unwrap()
            .iter()
            .find(|k| k.at.1 == Some([3; 8]))
            .unwrap();
        let Some(Bind::Live(cell)) = kept
            .prev
            .as_ref()
            .unwrap()
            .bound(&spec.state.base)
            .map(|b| b.bind.clone())
        else {
            panic!("the mint read live");
        };
        drop(held);
        let now = index.reads.live(cell);
        assert!(matches!(now.held, Held::Present(_)));
        let cell = index.reads.live.get(cell).unwrap();
        cell.at.replace(Some(Arc::new(Live { slot: 29, ..now })));
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter)
        );
    }

    /// **A publish of another slot between two boundaries of one
    /// transaction breaks the link**: the second is on that slot's state,
    /// not on the first's, and the slot's next trade is `other_writer`.
    ///
    /// Red (a same-place link taken without its state before): judged.
    #[test]
    fn another_slots_publish_between_two_boundaries_breaks_the_link() {
        let (store, index, spec) = moving_pool(93);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        let mut a = spec;
        a.state.fee_bps = 31;
        let keys = [a.key, a.state.base_vault, a.state.quote_vault];
        trade_of(&mut w, &mut f, &a, reserves(1), 30, Some(3), &keys[..2]);
        // Slot 31's write of the pool's own account.
        let mut y = spec;
        y.state.fee_bps = 77;
        trade_of(&mut w, &mut f, &y, reserves(1), 31, Some(8), &[y.key]);
        // Transaction 3 told with its balances, its quote vault's the first
        // word of it: published again on 31's.
        let b = balances(&spec, reserves(0), reserves(1), 30, 5);
        seen_tx_with(&mut w, &mut f, 30, 3, 5, b, keys.to_vec());
        f.boundary(&mut w);
        // Transaction 4 at 7, its vaults alone.
        seen_tx(&mut w, &mut f, 30, 4, 7);
        let vaults = [spec.state.base_vault, spec.state.quote_vault];
        trade_of(&mut w, &mut f, &a, reserves(2), 30, Some(4), &vaults);
        let places: Vec<_> = lock(&index.befores.held)
            .by_pool
            .get(&spec.key)
            .unwrap()
            .iter()
            .filter(|k| k.at.0 == 30)
            .map(|k| k.index)
            .collect();
        assert_eq!(places, [Some(5), Some(5), Some(7)]);
        assert!(lock(&index.befores.held).older.is_empty());
        assert_eq!(
            index.before(&spec.key, 30, [4; 8]).err(),
            Some(NoBefore::OtherWriter),
            "the second boundary of 3 is on slot 31's state"
        );
    }

    /// **One transaction told again at a lower place is no link**: its
    /// writes told at 9, then again at 2: the places fall, and the slot's
    /// next trade is `other_writer`.
    ///
    /// Red (a link of one transaction taken at any place): judged.
    #[test]
    fn one_transaction_told_again_at_a_lower_place_is_no_link() {
        let (store, index, spec) = moving_pool(94);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            5,
            Told::After(9),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            5,
            Told::After(2),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(3),
            33,
            30,
            6,
            Told::Before(10),
        );
        let places: Vec<_> = lock(&index.befores.held)
            .by_pool
            .get(&spec.key)
            .unwrap()
            .iter()
            .filter(|k| k.at.0 == 30)
            .map(|k| k.index)
            .collect();
        assert_eq!(places, [Some(9), Some(2), Some(10)]);
        assert_eq!(
            index.before(&spec.key, 30, [6; 8]).err(),
            Some(NoBefore::OtherWriter),
            "9 then 2"
        );
    }

    /// **A writer is published only by a publish of its own**: a writer of
    /// the slot whose write never came, and other transactions' publishes
    /// of the slot and of the next at its place: `other_writer`.
    ///
    /// Red (a writer matched by another transaction's publish): judged.
    #[test]
    fn a_writer_is_published_only_by_a_publish_of_its_slot() {
        let (store, index, spec) = moving_pool(95);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        told_writable(&mut w, &mut f, &spec, 30, 9, 6);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            31,
            4,
            Told::Before(6),
        );
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter),
            "slot 31's publish at 6 is not 9's"
        );
    }

    /// **A writer whose signature published the pool in another slot is
    /// remembered**: a fork's slot published it, its own did not:
    /// `other_writer`.
    ///
    /// Red (a publish of the signature in any slot taken as its own): the
    /// writer not remembered, judged.
    #[test]
    fn a_writer_published_in_another_slot_is_remembered() {
        let (store, index, spec) = moving_pool(96);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        trade(&mut w, &mut f, &spec, reserves(1), 29, Some(9));
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            3,
            Told::Before(5),
        );
        told_writable(&mut w, &mut f, &spec, 30, 9, 4);
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter),
            "9 at 30 wrote the pool, unseen"
        );
    }

    /// **A transaction told before its writes, a boundary between, is
    /// matched by its publish**: the loop tells a boundary when its queue
    /// is empty, so a transaction told before its writes may be published
    /// at a boundary of its own after it, which keeps no place. Its writer
    /// is matched by its signature: its own fill, and the next slot's on
    /// its state, judged.
    ///
    /// Red (a writer matched by its place): `other_writer` for both.
    #[test]
    fn a_transaction_told_before_its_writes_across_a_boundary_is_matched() {
        let (store, index, spec) = moving_pool(80);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        trade(&mut w, &mut f, &spec, [1_000_000, 2_000_000], 10, Some(1));
        let keys = [spec.key, spec.state.base_vault, spec.state.quote_vault];
        seen_tx_with(&mut w, &mut f, 20, 2, 4, Vec::new(), keys.to_vec());
        f.boundary(&mut w);
        let mut s = spec;
        s.state.fee_bps = 29;
        trade_of(
            &mut w,
            &mut f,
            &s,
            [1_001_000, 1_998_000],
            20,
            Some(2),
            &keys,
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        let own = index.before(&spec.key, 20, [2; 8]).err();
        let next = index.before(&spec.key, 30, [3; 8]).err();
        assert_eq!((own, next), (None, None), "its own fill, the next slot's");
    }

    /// **A writer told is no proof against a fill until its boundary is
    /// over**: the first trade of slot 30 published, the next transaction
    /// of the slot told as taking the pool writable, its boundary under way:
    /// a look then (the self-check's, on its own thread) still gives the
    /// first trade's state before; the boundary over with no publish of the
    /// pool, a write of it that never came, it does not.
    ///
    /// Red (the writer handed to the index when told): `other_writer` in
    /// the boundary under way, as the self-check's test met under load.
    #[test]
    fn a_writer_told_is_seen_once_its_boundary_is_over() {
        let (store, index, spec) = moving_pool(93);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(1),
        );
        assert!(
            index.before(&spec.key, 30, [3; 8]).is_ok(),
            "the first trade"
        );
        seen_tx_with(&mut w, &mut f, 30, 4, 2, Vec::new(), vec![spec.key]);
        assert!(
            index.before(&spec.key, 30, [3; 8]).is_ok(),
            "a look in the boundary under way"
        );
        f.boundary(&mut w);
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter),
            "the boundary over, the pool not published"
        );
    }

    /// **A writer matched by its publish is let go at once**: 5,000
    /// transactions of one slot told before their writes, each then
    /// published, leave the table of writers empty and none let go at its
    /// cap.
    ///
    /// Red (a matched writer kept to its age): the table full, the slot
    /// let go.
    #[test]
    fn a_writer_matched_by_its_publish_is_let_go_at_once() {
        let (_, index) = parts_kept(1);
        let befores = &index.befores;
        let pool = Address::new_from_array([3; 32]);
        for n in 0..5_000u64 {
            let cause = n.to_le_bytes();
            befores.wrote(30, cause, pool);
            let mut k = kept(30, 1);
            k.at = (30, Some(cause));
            befores.push(pool, k, 30);
        }
        let held = lock(&befores.held);
        assert!(held.writers.is_empty() && held.writers_lost.of.is_empty());
    }

    /// **On one trade of the slot, balances shown are no proof by
    /// themselves**: a write of a vault refused as older in the slot, and
    /// the fill's balances before passed: the vault is not judged as the
    /// state before held it.
    ///
    /// Red: the refusals skipped for every vault a balance is shown of
    /// (not only those replaced by it): judged on the stale vault.
    #[test]
    fn a_balance_shown_alone_does_not_set_a_refusal_aside() {
        let (store, index, spec) = moving_pool(81);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        let vaults = vaults_of(&spec);
        trade_numbered(&mut w, &mut f, &spec, reserves(2), 30, 4, &vaults, 20);
        trade_numbered(&mut w, &mut f, &spec, reserves(1), 30, 3, &vaults[..1], 10);
        assert_eq!(lock(&index.befores.held).older.len(), 1, "refused as older");
        let truth = [reserves(1)[0], reserves(0)[1]];
        let told = shown(&spec, truth, 30);
        match index.before_shown(&spec.key, 30, [4; 8], &told, &[], &named) {
            Err(why) => assert_eq!(why, NoBefore::OtherWriter),
            Ok(before) => {
                let Held::Present(vault) = before.get(&spec.state.base_vault) else {
                    panic!("the vault held");
                };
                let read = dad_token::account::decode(&vault.data, &vault.owner).unwrap();
                assert_eq!(read.amount, truth[0], "judged on the stale vault");
            }
        }
    }

    /// **The balances shown prove the vaults alone**: two trades of the
    /// slot that move the vaults alone, and a write of the pool's own
    /// account in the slot refused as older: `other_writer`, balances
    /// shown or not.
    ///
    /// Red: every refusal set aside where the balances prove the vaults.
    #[test]
    fn a_refused_write_of_the_pool_is_not_set_aside_by_the_balances() {
        let (store, index, spec) = moving_pool(82);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        let vaults = vaults_of(&spec);
        trade_numbered(&mut w, &mut f, &spec, reserves(1), 30, 3, &vaults, 20);
        // Transaction 4 writes the pool's own account too, its bytes
        // unmoved: it publishes nothing of it, and holds it at its order.
        let with_pool = [vaults[0], vaults[1], spec.key];
        trade_numbered(&mut w, &mut f, &spec, reserves(2), 30, 4, &with_pool, 30);
        let told = shown(&spec, reserves(1), 30);
        let got = index.before_shown(&spec.key, 30, [4; 8], &told, &[], &named);
        assert!(got.is_ok(), "proven by its balances: {:?}", got.err());
        let mut s = spec;
        s.state.fee_bps = 77;
        trade_numbered(&mut w, &mut f, &s, reserves(2), 30, 5, &[s.key], 10);
        assert_eq!(lock(&index.befores.held).older.len(), 1, "refused as older");
        assert_eq!(
            index
                .before_shown(&spec.key, 30, [4; 8], &told, &[], &named)
                .err(),
            Some(NoBefore::OtherWriter),
            "the pool's own account, before the trade in the chain"
        );
    }

    /// **A transaction whose writes publish at two boundaries**: told
    /// before them, its pool's account published at one boundary and its
    /// vaults at the next, its writer let go at the first. Its own fill is
    /// judged on the state before the first, and the next slot's fill on
    /// the state the second left.
    ///
    /// Red (a fill judged on its transaction's last publish): its own fill
    /// on the state its first boundary left.
    #[test]
    fn a_transaction_published_at_two_boundaries() {
        let (store, index, spec) = moving_pool(81);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        let found = published_pays(&index, &spec);
        let keys = [spec.key, spec.state.base_vault, spec.state.quote_vault];
        seen_tx_with(&mut w, &mut f, 30, 3, 5, Vec::new(), keys.to_vec());
        let mut s = spec;
        s.state.fee_bps = 31;
        trade_of(&mut w, &mut f, &s, reserves(1), 30, Some(3), &[spec.key]);
        assert!(lock(&index.befores.held).writers.is_empty(), "matched");
        trade_of(&mut w, &mut f, &s, reserves(1), 30, Some(3), &keys[1..]);
        let left = published_pays(&index, &spec);
        assert_ne!(found, left);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            40,
            4,
            Told::Before(1),
        );
        let own = index.before(&spec.key, 30, [3; 8]).map(|b| pays(&b, &spec));
        let next = index.before(&spec.key, 40, [4; 8]).map(|b| pays(&b, &spec));
        assert_eq!((own, next), (Ok(found), Ok(left)));
    }

    /// **A transaction that writes two kept pools is matched by each
    /// pool's own publish**: told before its writes, the first pool's came
    /// and the second's never did: the first's fills judged, the second's
    /// next one `other_writer`.
    ///
    /// A writer of the second pool alone, whose write never came, leaves
    /// the first's fills judged.
    ///
    /// Red (a writer let go by its transaction's publish of another pool,
    /// or another pool's writer read): the second judged, or the first
    /// not.
    #[test]
    fn a_writer_of_two_pools_is_matched_by_each_pools_publish() {
        let (store, index, a) = moving_pool(82);
        let b = VaultsSpec::new(pool_key(83), mint(3), mint(4), [1_000_000, 2_000_000]);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &a);
        trade(&mut w, &mut f, &b, [1_000_000, 2_000_000], 21, Some(11));
        trade(&mut w, &mut f, &b, [1_001_000, 1_998_000], 22, Some(12));
        let keys = vec![
            a.key,
            a.state.base_vault,
            a.state.quote_vault,
            b.key,
            b.state.base_vault,
            b.state.quote_vault,
        ];
        seen_tx_with(&mut w, &mut f, 30, 3, 5, Vec::new(), keys);
        // A writer of the second pool alone, whose write never came.
        told_writable(&mut w, &mut f, &b, 30, 9, 6);
        moving(&mut w, &mut f, &a, reserves(1), 31, 30, 3, Told::Never);
        assert_eq!(lock(&index.befores.held).writers.len(), 2, "b's wait");
        moving(&mut w, &mut f, &a, reserves(2), 32, 40, 4, Told::Before(1));
        moving(&mut w, &mut f, &b, reserves(1), 33, 40, 6, Told::Before(2));
        let got = (
            index.before(&a.key, 30, [3; 8]).err(),
            index.before(&a.key, 40, [4; 8]).err(),
            index.before(&b.key, 40, [6; 8]).err(),
        );
        assert_eq!(got, (None, None, Some(NoBefore::OtherWriter)));
    }

    /// **A writer whose write of the pool's account is of the same bytes
    /// is matched**: a transaction told before its writes that takes the
    /// pool writable and leaves it as it was, whose write of it comes, is
    /// published at its boundary, moving nothing: the next fill judged.
    ///
    /// Red (a publish that moves nothing not kept): `other_writer`.
    #[test]
    fn a_writer_of_the_same_bytes_is_matched() {
        let (store, index, spec) = moving_pool(84);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        seen_tx_with(&mut w, &mut f, 30, 3, 5, Vec::new(), vec![spec.key]);
        let same = [1_001_000, 1_998_000];
        trade_of(&mut w, &mut f, &spec, same, 30, Some(3), &[spec.key]);
        assert!(lock(&index.befores.held).writers.is_empty(), "matched");
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            40,
            4,
            Told::Before(1),
        );
        assert_eq!(index.before(&spec.key, 40, [4; 8]).err(), None);
    }

    /// **Two transactions of a slot whose signatures share the bytes kept
    /// are not one**: X then W, at places 1 and 2 of slot 30, the first
    /// eight bytes of their signatures the same. W found the state X left;
    /// the index cannot tell which fill is asked, so it gives none.
    ///
    /// Red without the check of their places: the state before X given,
    /// which W did not find.
    #[test]
    fn two_transactions_sharing_the_bytes_kept_are_not_one() {
        let (store, index, spec) = moving_pool(85);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            7,
            Told::Before(1),
        );
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(2),
            32,
            30,
            7,
            Told::Before(2),
        );
        assert_eq!(
            index.before(&spec.key, 30, [7; 8]).err(),
            Some(NoBefore::OtherWriter)
        );
    }

    /// **A writer is let go only by a publish of its own slot**: told at
    /// 30 as taking the pool writable, its write never came there; its
    /// signature published the pool at 31, as on another fork. The fill of
    /// slot 30 after it: `other_writer`.
    ///
    /// Red (a writer let go by a publish of its signature in any slot):
    /// judged.
    #[test]
    fn a_writer_is_let_go_only_by_a_publish_of_its_slot() {
        let (store, index, spec) = moving_pool(86);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        told_writable(&mut w, &mut f, &spec, 30, 9, 4);
        moving(
            &mut w,
            &mut f,
            &spec,
            reserves(1),
            31,
            30,
            3,
            Told::Before(5),
        );
        moving(&mut w, &mut f, &spec, reserves(2), 32, 31, 9, Told::Never);
        assert_eq!(lock(&index.befores.held).writers.len(), 1, "30's waits");
        assert_eq!(
            index.before(&spec.key, 30, [3; 8]).err(),
            Some(NoBefore::OtherWriter),
            "9 at 30 wrote the pool, unseen"
        );
    }

    /// **A write of the slot before that comes after the fill's
    /// transaction was told leaves no state before**: the last trade of
    /// slot 30 told, then slot 31's trade told (its balances publish the
    /// pool), then slot 30's write of the pool's account, then slot 31's.
    /// The state slot 31's first publish replaced lacks slot 30's last
    /// write, and that write was not refused (it is newer than the one
    /// held): the publish of slot 30 kept after the fill's says so. A
    /// later slot's trade, told after every write before it, is judged.
    ///
    /// Red without the publishes kept after the fill's read: slot 31's
    /// fill is judged on the state without slot 30's last write (a pool
    /// that prices on its own account read as a model quote 1 to 2% off
    /// its fill).
    #[test]
    fn a_write_of_the_slot_before_come_after_the_fill_was_told_gives_no_state_before() {
        let (store, index, spec) = moving_pool(91);
        let mut f = index.follower().unwrap();
        let mut w = store.writer().unwrap();
        warmed(&mut w, &mut f, &spec);
        // The transaction `cause`, the `n`-th trade, told at `at` in `slot`
        // with its vaults' balances.
        let told = |w: &mut dad_ingest::Writer<'_>,
                    f: &mut IndexFollower,
                    slot: u64,
                    cause: u8,
                    at: u32,
                    n: u64| {
            w.slot(&SlotSeen {
                slot,
                parent: None,
                status: SlotStatus::Processed,
            });
            w.place([cause; 8], slot, at);
            let shown = balances(&spec, reserves(n - 1), reserves(n), slot, at);
            seen_tx_with(w, f, slot, cause, at, shown, vec![spec.key]);
        };
        // Its write of the pool's own account alone, its fee moved.
        let wrote = |w: &mut dad_ingest::Writer<'_>,
                     f: &mut IndexFollower,
                     slot: u64,
                     cause: u8,
                     n: u64| {
            let mut s = spec;
            s.state.fee_bps = 30 + 40 * n as u16;
            s.reserves = reserves(n);
            let mut chain = Chain::new();
            s.put(&mut chain);
            let mut write = write(s.key, &account_of(&chain, &s.key), slot);
            write.cause = Some([cause; 8]);
            let role = f.role(&write);
            let put = w.put(write.clone(), role, Origin::Feed);
            f.written(w, &put, &write);
        };
        told(&mut w, &mut f, 30, 4, 85, 1);
        wrote(&mut w, &mut f, 30, 4, 1);
        f.boundary(&mut w);
        told(&mut w, &mut f, 30, 5, 209, 2);
        f.boundary(&mut w);
        told(&mut w, &mut f, 31, 6, 150, 3);
        f.boundary(&mut w);
        let lacking = published_pays(&index, &spec);
        wrote(&mut w, &mut f, 30, 5, 2);
        f.boundary(&mut w);
        let found = published_pays(&index, &spec);
        assert_ne!(lacking, found, "slot 30's last write moved the pool");
        wrote(&mut w, &mut f, 31, 6, 3);
        f.boundary(&mut w);
        let left = published_pays(&index, &spec);
        assert_eq!(
            index.before(&spec.key, 31, [6; 8]).err(),
            Some(NoBefore::OtherWriter)
        );
        told(&mut w, &mut f, 32, 7, 30, 4);
        wrote(&mut w, &mut f, 32, 7, 4);
        f.boundary(&mut w);
        let before = index.before(&spec.key, 32, [7; 8]).expect("in order");
        assert_eq!(pays(&before, &spec), left);
    }

    /// **A fill is judged whoever else paid into the vaults its pool only
    /// pays into**, in its slot and before it: what they hold is nothing
    /// of its quote.
    ///
    /// Red (a balance taken for a move): `live_written`, for every fill of
    /// a pool that shares its fee vault with one that traded in the slot.
    #[test]
    fn a_fill_is_judged_whoever_else_paid_into_the_vaults_in_the_slot() {
        for (paid, err) in [(false, Some(NoBefore::LiveWritten)), (true, None)] {
            let (store, index) = parts_kept(1);
            let mut f = index.follower().unwrap();
            let mut w = store.writer().unwrap();
            let spec = shared_pool(77).paid(paid);
            shared_warmed(&mut w, &mut f, &spec);
            seen_tx(&mut w, &mut f, 30, 9, 4);
            let other = [1_001_500, 1_998_000];
            trade_vaults(&mut w, &mut f, &spec, other, 30, Some(9));
            let to = [1_003_000, 1_994_000];
            moving(&mut w, &mut f, &spec, to, 32, 30, 3, Told::Before(5));
            assert_eq!(index.before(&spec.key, 30, [3; 8]).err(), err, "{paid}");
        }
    }
}
