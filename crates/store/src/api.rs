//! The store's face: what a reader and the writer call, and what they are
//! answered. Its body is the map of the store's other modules; the
//! [`model`](crate::model) is the oracle it is held to.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_source::{AccountWrite, BalanceWrite, Gap, SlotSeen};
use dad_token::rent::NoRate;
use dad_venue::{Account, Accounts, Address, Clock, Held, Role};

use crate::coverage::Cover;
use crate::fresh::{Seen, Units, Uses};
use crate::head::Head;
use crate::histogram::{bucket_of, Ages};
use crate::keys::Hasher;
use crate::owners::{self, Numbers, Owners, OVERFLOW};
use crate::ring::Ring;
use crate::row::{Flags, State};
use crate::slab::{Locked, Shard};
use crate::sweep::Cut;
use crate::watched::{Watched, WATCHED};

/// **A write further than this past the head is stamped with the head**,
/// and counted: a provider's clock never moves the store's ahead.
pub const AHEAD: u64 = 64;

/// **A clock further than this behind the head is not held**
/// ([`Store::clock`]): no quote that needs the time is priced on it.
pub const CLOCK_BEHIND: u64 = 256;

/// What an account's bytes are counted at beside their length: the two
/// counts of the `Arc` that holds them, the whole rounded up to 8, as the
/// allocator holds it ([`data_bytes`](crate::data_bytes)).
pub const DATA_BYTES: u64 = 16;
/// **How much faster a far array ages** than everything else
/// ([`Class::Far`]): what [`Writer::sweep`] forgets first.
pub const FAR_AGES: u64 = 8;
/// **How much faster what a follower holds of a unit beside its rows
/// ages** ([`Class::State`], [`Writer::state`]): forgotten before the unit,
/// after its far arrays.
pub const STATE_AGES: u64 = 2;

/// **How long a balance waits for its account to be wanted**, in slots
/// behind the head ([`Writer::put_balance`]): a transaction's balances
/// may come before the write that makes a pool want its vault.
pub const WAIT_SLOTS: u64 = 2;
/// The most balances that wait at once; past it the oldest goes, counted.
pub const WAITING: usize = 4_096;

/// The part the rows are: the state tier.
pub const ROWS: PartSpec = PartSpec {
    name: "store.rows",
    tier: Tier::State,
    bound: Bound::Rest,
};
/// The part the accounts' bytes are: the state tier.
pub const DATA: PartSpec = PartSpec {
    name: "store.data",
    tier: Tier::State,
    bound: Bound::Rest,
};
/// **The shards' first structures** (a table of keys, a chunk of rows
/// and its list each): a fixed part, a store's of [`RowId::SHARDS`]
/// shards to the byte. A ledger that declares it has a store make them
/// with its shards and count them here, outside the state tier, which
/// forgetting could never give them back to; a store of fewer shards
/// counts what it made. A ledger that does not declare it lists it as
/// asked for and not declared, and its store makes them as it did before
/// the part was.
pub const SHARDS: PartSpec = PartSpec {
    name: "store.shards",
    tier: Tier::Fixed,
    bound: Bound::Bytes(RowId::SHARDS as u64 * crate::slab::FIRST_BYTES),
};
/// The store's parts of the ledger, which a router declares among its
/// own ([`Store::new`]).
pub const PARTS: [PartSpec; 3] = [ROWS, DATA, SHARDS];
/// **The least state tier a router starts with**: the ring of ages at its
/// most (room for twice the window of buckets, 7,340,032 bytes), which
/// the store must have room to grow to for a write as far behind the
/// head as the window, or a head that jumps as far, and a mebibyte beside
/// it for the writer's tables and pools' accounts: 8 MiB. At it a new
/// pool is admitted whatever the store forgets for it, while what never
/// shrinks fits that mebibyte with them: the table of units and their use
/// stamps, 52 bytes a unit number up to the highest the index gave,
/// grown by doubling. The index gives its places back as pools leave, so
/// that number is the most pools it held at once and a few. A state tier
/// under it is refused at start, naming the memory's limit.
pub const STATE_LEAST: u64 = crate::histogram::RING_MOST + (1 << 20);
/// **The balances that wait** ([`WAITING`] of them at most): a fixed part,
/// declared beside [`PARTS`] where a router counts it; each is counted at
/// the size of a [`BalanceWrite`].
pub const BALANCES: PartSpec = PartSpec {
    name: "store.balances",
    tier: Tier::Fixed,
    bound: Bound::Bytes(WAITING as u64 * size_of::<BalanceWrite>() as u64),
};

/// **A row of the store**: its shard in the high 10 bits, its place in
/// the shard in the low 22. Good while the row is held: a row never moves,
/// and a place freed may be given to another key ([`Store::get_at`]
/// checks the key).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RowId(u32);

impl RowId {
    /// The most shards a store has.
    pub const SHARDS: u32 = 1 << 10;
    /// The most places a shard has.
    pub const PLACES: u32 = 1 << 22;
    /// No row: what a want the store could not give a place answers
    /// (a refusal, counted, which must not happen). No key is held at it.
    pub const NONE: RowId = RowId(u32::MAX);

    /// The row at `place` of `shard`; `None` past either bound.
    pub const fn new(shard: u32, place: u32) -> Option<RowId> {
        if shard < Self::SHARDS && place < Self::PLACES {
            Some(RowId(shard << 22 | place))
        } else {
            None
        }
    }

    pub const fn shard(self) -> u32 {
        self.0 >> 22
    }

    pub const fn place(self) -> u32 {
        self.0 & (Self::PLACES - 1)
    }

    /// Its 32 bits, as a list of rows keeps it.
    pub(crate) const fn raw(self) -> u32 {
        self.0
    }

    pub(crate) const fn from_raw(raw: u32) -> RowId {
        RowId(raw)
    }
}

/// **Where a write came from**, which decides what it may replace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    /// The feed: ordered by slot, then by the stream's order.
    Feed,
    /// A read from the node: it replaces only at a higher slot, or an
    /// image a balance made ([`Writer::put_balance`]) at its own slot.
    Read,
    /// A token balance a transaction left ([`Writer::put_balance`]). Put
    /// with [`Writer::put`], it has no place in its slot, and replaces only
    /// at a higher slot, as a read does.
    Balance,
    /// A snapshot's record: it replaces nothing the chain wrote, only
    /// another snapshot's record of a lower slot, and never fills the row
    /// of a watched input (the `Clock` and `Rent` sysvars).
    Snapshot,
}

/// **What a put did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Put {
    /// The key was not held, or its row awaited bytes: it is now.
    New(RowId),
    /// It replaced what the row held.
    Replaced(RowId),
    /// The row holds something it may not replace: a later slot, a later
    /// write of the stream, or an account's bytes a balance does not
    /// replace. Counted.
    Older(RowId),
    /// Not admitted: no venue claims the account and nothing wanted it
    /// (counted by owner); or a balance for an account not wanted, for one
    /// whose bytes are not a token account's, or one that moved nothing for
    /// a row awaiting bytes.
    Unwanted,
}

impl Put {
    /// The row, where there is one.
    pub fn row(self) -> Option<RowId> {
        match self {
            Put::New(at) | Put::Replaced(at) | Put::Older(at) => Some(at),
            Put::Unwanted => None,
        }
    }

    /// Whether what the row holds changed.
    pub fn changed(self) -> bool {
        matches!(self, Put::New(_) | Put::Replaced(_))
    }
}

/// **What a reader is answered.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Got {
    /// The account, the slot it is of, and its row.
    Present(Account, u64, RowId),
    /// Proven not on chain at that slot.
    Absent(u64),
    /// Not held: never written, forgotten, or wanted and not read yet.
    NotHeld,
}

/// **A unit of forgetting**: the number of the pool whose accounts it is
/// (the index's), or [`UnitId::NONE`] for an account that stands alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UnitId(pub u32);

impl UnitId {
    /// No unit: an account alone.
    pub const NONE: UnitId = UnitId(u32::MAX);
}

/// **What an account is to the unit that wants it**, which orders what
/// goes first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Class {
    /// One pool's own: it leaves with the pool.
    Own,
    /// An array of a pool that walks, past the three nearest its price
    /// each way: it ages [`FAR_AGES`] times as fast, and leaves alone.
    Far,
    /// Read by more than one unit: it leaves with the last.
    Shared,
    /// **What a follower holds of a unit beside its rows**, its state
    /// ([`Writer::state`]): no row's class, only what a sweep forgets
    /// ([`Evicted`]). It ages [`STATE_AGES`] times as fast as its unit, and
    /// goes alone, before the unit. A row wanted or joined as it is the
    /// unit's own.
    State,
}

/// **What the slot lane said, as the store took it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotVerdict {
    /// The head after it; 0 while there is none.
    pub head: u64,
    /// Whether it moved the head.
    pub advanced: bool,
    /// Whether the slot is dead: its writes are to be read again.
    pub dead: bool,
}

/// **How far back the store follows the chain without a hole**, and how
/// far the repair of its holes went: an account held is unverified while a
/// repair runs and it was last written before the slot the repair still
/// reads up to ([`Coverage::unverified`], [`Store::unverified`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Coverage {
    /// The end of the latest hole: an account last written before this
    /// slot may have missed a write in it.
    pub covered_since: u64,
    /// The end of the latest hole whose repair is done: every account the
    /// store held below it was read again at or past it, or shown not
    /// written in the hole. Never past `covered_since`.
    pub reread_done_to: u64,
    /// While a repair runs, the slot what is unverified was written before:
    /// `covered_since`, or the end of an earlier hole where those after it
    /// are repaired and it is not ([`Writer::repaired_past`]).
    pub unread_below: u64,
}

/// **What the store forgets to make room**, handed to whoever follows it
/// before it goes ([`Writer::sweep`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Evicted {
    /// The pool whose accounts go, or [`UnitId::NONE`] for an account
    /// alone.
    pub unit: UnitId,
    /// The account that goes; for a whole unit, the first of its own by
    /// address.
    pub key: Address,
    /// [`Class::Own`] for a whole unit or an account alone,
    /// [`Class::Far`] for one far array of the unit, [`Class::State`] for
    /// what the follower holds of the unit beside its rows (`key` is then
    /// the unit's, and no row goes).
    pub class: Class,
    /// Its age in slots, as the order of forgetting counts it.
    pub age: u64,
}

/// What a follower freed of its own when the store forgot a unit, or the
/// state it held of one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Freed {
    pub bytes: u64,
}

impl Freed {
    pub const NOTHING: Freed = Freed { bytes: 0 };
}

/// **What one sweep did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Swept {
    /// The rows it let go.
    pub rows: u32,
    /// The units, far arrays, accounts alone and states it forgot.
    pub evicted: u32,
    /// The bytes of the store it freed.
    pub bytes: u64,
    /// What the follower said it freed.
    pub freed: u64,
}

/// **What the store counted.**
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Counts {
    /// Writes stamped with the head, being too far past it.
    pub stamped: u64,
    /// Puts refused by the order.
    pub older: u64,
    /// Two writes of one slot the stream did not order: the last won.
    pub ties: u64,
    /// Writes not admitted, by owner.
    pub dropped: BTreeMap<Address, u64>,
    /// Rows a shard had no place for: a refusal, which must not happen.
    pub refused: u64,
    /// Balances that waited and were pushed out by newer ones.
    pub waited_out: u64,
}

/// The store's counts as it keeps them, each written by the writer alone.
#[derive(Debug, Default)]
pub(crate) struct Tally {
    pub stamped: AtomicU64,
    pub older: AtomicU64,
    pub ties: AtomicU64,
    pub refused: AtomicU64,
    pub waited_out: AtomicU64,
}

impl Tally {
    pub fn add(count: &AtomicU64) {
        count.fetch_add(1, Ordering::Relaxed);
    }
}

/// **The accounts the router holds.** See the [crate](crate).
pub struct Store {
    pub(crate) shards: Box<[Locked]>,
    pub(crate) hasher: Hasher,
    pub(crate) owners: Owners,
    pub(crate) head: Head,
    pub(crate) cover: Cover,
    pub(crate) watched: Watched,
    pub(crate) ledger: Arc<Ledger>,
    pub(crate) rows_part: Option<PartId>,
    pub(crate) data_part: Option<PartId>,
    pub(crate) balances_part: Option<PartId>,
    /// Where the shards' first structures are counted ([`SHARDS`]), and
    /// what they were counted at.
    pub(crate) shards_part: Option<PartId>,
    pub(crate) fixed: u64,
    pub(crate) tally: Tally,
    /// Places let go and not given again.
    pub(crate) free: AtomicU64,
    /// The units' use stamps.
    pub(crate) uses: Uses,
    /// The last cutoff read.
    pub(crate) cut: Cut,
    /// How many times the writer took a shard to change it.
    pub(crate) writes: Arc<AtomicU64>,
    writer: AtomicBool,
}

impl Store {
    /// **A store** whose rows and bytes are the parts [`ROWS`] and [`DATA`]
    /// of `ledger` (where it lacks them, nothing is counted; the balances
    /// that wait are [`BALANCES`]), in `shards` shards (1 to
    /// [`RowId::SHARDS`]), holding the `Clock` and `Rent` sysvars from the
    /// start. Where `ledger` declares [`SHARDS`], each shard is made with
    /// its first structures, counted there; else they are made as the
    /// shard needs them, among the rows, and the ledger lists the part as
    /// asked for and not declared. `owners` are the owners rows name by
    /// number, in this order: the registry's programs and what they load,
    /// the token and system programs, the loaders, the sysvars' owner;
    /// another gets a number when a row of it is kept or a write of it
    /// dropped.
    pub fn new(ledger: Arc<Ledger>, owners: &[Address], shards: u32) -> Store {
        Store::keyed(ledger, owners, shards, Hasher::new())
    }

    /// **A store whose keys' hash is keyed by `secret`**, a test's, so
    /// that where each key lies, and so what each shard weighs, is the
    /// same at every run.
    #[cfg(test)]
    pub(crate) fn with_secret(
        ledger: Arc<Ledger>,
        owners: &[Address],
        shards: u32,
        secret: [u64; 5],
    ) -> Store {
        Store::keyed(ledger, owners, shards, Hasher::with_secret(secret))
    }

    fn keyed(ledger: Arc<Ledger>, owners: &[Address], shards: u32, hasher: Hasher) -> Store {
        let shards = shards.clamp(1, RowId::SHARDS);
        let writes = Arc::new(AtomicU64::new(0));
        let shards_part = ledger.part(SHARDS.name);
        let mut store = Store {
            shards: (0..shards)
                .map(|_| Locked::new(writes.clone(), shards_part.is_some()))
                .collect(),
            hasher,
            owners: owners::table(owners).0,
            head: Head::default(),
            cover: Cover::default(),
            watched: Watched::default(),
            rows_part: ledger.part(ROWS.name),
            data_part: ledger.part(DATA.name),
            balances_part: ledger.part(BALANCES.name),
            shards_part,
            fixed: 0,
            ledger,
            tally: Tally::default(),
            free: AtomicU64::new(0),
            uses: Uses::default(),
            cut: Cut::default(),
            writes,
            writer: AtomicBool::new(false),
        };
        // The shards' first structures, made with them: a fixed part where
        // the ledger declares it, else among the rows.
        let made: u64 = store.shards.iter().map(|l| l.read().bytes()).sum();
        match (store.shards_part, store.rows_part) {
            (Some(part), _) => {
                store.ledger.charge(part, shards, made);
                store.fixed = made;
            }
            (None, Some(part)) => store.ledger.charge(part, 0, made),
            (None, None) => {}
        }
        for key in WATCHED {
            let (s, tag) = store.locate(&key);
            let mut shard = store.shards[s as usize].write();
            let (before, free) = (shard.bytes(), shard.free_count());
            if let Some(place) = shard.admit(tag, key) {
                store.made_row(shard.bytes() - before, (free, shard.free_count()));
                if let Some(row) = shard.row_mut(place) {
                    row.flags.set(Flags::PINNED, true);
                    row.flags.set(Flags::WANTED, true);
                }
            }
        }
        store
    }

    /// **The one writer**, the first time it is asked for; `None` after.
    pub fn writer(&self) -> Option<Writer<'_>> {
        (!self.writer.swap(true, Ordering::AcqRel)).then(|| self.made_writer())
    }

    /// The writer, its tables and the use stamps charged as made.
    fn made_writer(&self) -> Writer<'_> {
        let mut w = Writer {
            store: self,
            numbers: Numbers::new(&self.owners),
            ring: Ring::default(),
            units: Units::default(),
            ages: Ages::default(),
            episode: None,
            charged: 0,
            stale: Vec::new(),
            stamped: Vec::with_capacity(crate::fresh::STAMPED),
            deferred: Vec::new(),
            bare: false,
            places: crate::order::Places::default(),
            #[cfg(test)]
            looks: 0,
            #[cfg(test)]
            trace: Vec::new(),
            #[cfg(test)]
            asked: Vec::new(),
        };
        w.charge_tables();
        w
    }

    /// The shard of `key` and its tag.
    pub(crate) fn locate(&self, key: &Address) -> (u32, u32) {
        let hash = self.hasher.hash(key);
        (
            Hasher::shard(hash, self.shards.len() as u32),
            Hasher::tag(hash),
        )
    }

    /// What a reader is answered for the row at `place` of `shard`.
    fn answer(&self, shard: &Shard, s: u32, place: u32) -> Got {
        let Some(row) = shard.row(place) else {
            return Got::NotHeld;
        };
        match row.state() {
            State::Present => {
                let owner = match row.owner {
                    OVERFLOW => shard.overflow.get(&place).copied(),
                    n => self.owners.get(n),
                };
                match (owner, &row.data) {
                    (Some(owner), Some(data)) => Got::Present(
                        Account {
                            data: data.clone(),
                            owner,
                            lamports: row.lamports,
                        },
                        row.slot,
                        RowId::new(s, place).unwrap_or(RowId::NONE),
                    ),
                    _ => Got::NotHeld,
                }
            }
            State::Absent => Got::Absent(row.slot),
            State::Awaiting | State::Free => Got::NotHeld,
        }
    }

    /// The account at `key`, with its slot and row.
    pub fn get(&self, key: &Address) -> Got {
        let (s, tag) = self.locate(key);
        let shard = self.shards[s as usize].read();
        match shard.find(tag, key) {
            Some(found) => self.answer(&shard, s, found.place),
            None => Got::NotHeld,
        }
    }

    /// The account of the row `at`, if it is still `key`'s.
    pub fn get_at(&self, at: RowId, key: &Address) -> Got {
        let Some(locked) = self.shards.get(at.shard() as usize) else {
            return Got::NotHeld;
        };
        let shard = locked.read();
        match shard.row(at.place()) {
            Some(row) if row.key == *key && row.state() != State::Free => {
                self.answer(&shard, at.shard(), at.place())
            }
            _ => Got::NotHeld,
        }
    }

    /// **Whether the account held at `key` is an image a balance made**
    /// ([`Writer::put_balance`]): its amount, mint and wallet, not its
    /// whole bytes, which a read is to replace.
    pub fn partial(&self, key: &Address) -> bool {
        let (s, tag) = self.locate(key);
        let shard = self.shards[s as usize].read();
        shard
            .find(tag, key)
            .and_then(|found| shard.row(found.place))
            .is_some_and(|row| row.flags.has(Flags::PARTIAL))
    }

    /// **Where the account held at `key` was last written from**
    /// ([`Origin`]): `None` where nothing is held.
    pub fn origin(&self, key: &Address) -> Option<Origin> {
        let (s, tag) = self.locate(key);
        let shard = self.shards[s as usize].read();
        shard
            .find(tag, key)
            .and_then(|found| shard.row(found.place))
            .map(|row| row.flags.origin())
    }

    /// **Every key held**, an account or an absence, in the order of the
    /// addresses: what a rebuild reads.
    pub fn keys(&self) -> Vec<Address> {
        let mut keys = Vec::new();
        for locked in self.shards.iter() {
            let shard = locked.read();
            keys.extend(
                shard
                    .rows()
                    .filter(|(_, row)| matches!(row.state(), State::Absent | State::Present))
                    .map(|(_, row)| row.key),
            );
        }
        keys.sort_unstable();
        keys
    }

    /// **How many times the writer took a shard to change it**, counted
    /// before each take: equal before a reader reads accounts one by one
    /// and after, nothing it read was changed between, and what it read is
    /// all of one moment, the store as it was when the count was last that.
    pub fn writes(&self) -> u64 {
        self.writes.load(Ordering::Acquire)
    }

    /// The highest slot the slot lane showed; 0 before the first.
    pub fn head(&self) -> u64 {
        self.head.get().unwrap_or(0)
    }

    /// **The slot a restart resumes from**: set by a snapshot loaded whole,
    /// [`crate::snapshot::RESUME_MARGIN`] slots below the slot it was
    /// settled at ([`Store::settled`]); `None` on a cold start, after a file
    /// not read whole, or one saved with no slot settled.
    pub fn resume_from(&self) -> Option<u64> {
        self.head.resume()
    }

    /// **The slot the store follows the chain whole to**, as a save writes
    /// it: the slot the writer last said settled ([`Writer::settled`]), and
    /// below the least slot the chain left whose writes are not read again
    /// yet; 0 (none) while a repair runs, whose accounts held below the
    /// hole's end may have missed a write.
    pub fn settled(&self) -> u64 {
        if self.cover.get().repairing() {
            return 0;
        }
        let settled = self.head.settled();
        match self.dead_slots().first() {
            Some(dead) => settled.min(dead.saturating_sub(1)),
            None => settled,
        }
    }

    /// **The keys it holds**, accounts and absences and rows awaiting
    /// their bytes: one lock of each shard.
    pub fn keys_held(&self) -> u64 {
        self.shards
            .iter()
            .map(|locked| u64::from(locked.read().len()))
            .sum()
    }

    /// The chain's clock, from the `Clock` sysvar held; `None` where it is
    /// not held, does not read, or is more than [`CLOCK_BEHIND`] slots
    /// behind the head.
    pub fn clock(&self) -> Option<Clock> {
        self.watched.clock(self.head())
    }

    /// What a byte costs to keep rent-exempt, from the `Rent` sysvar held
    /// (`dad_token::rent::rate`); [`NoRate::NotTheSysvar`] where it is not
    /// held.
    pub fn rent(&self) -> Result<u64, NoRate> {
        self.watched.rent()
    }

    /// How far back it follows the chain without a hole, and how far the
    /// repair of its holes went.
    pub fn coverage(&self) -> Coverage {
        self.cover.get()
    }

    /// **What it counted.** The writes dropped are by owner; those of an
    /// owner past the owners' table, which has room for 65,535, are
    /// [`Store::dropped_beyond`].
    pub fn counts(&self) -> Counts {
        let load = |count: &AtomicU64| count.load(Ordering::Relaxed);
        Counts {
            stamped: load(&self.tally.stamped),
            older: load(&self.tally.older),
            ties: load(&self.tally.ties),
            dropped: self.owners.dropped().0,
            refused: load(&self.tally.refused),
            waited_out: load(&self.tally.waited_out),
        }
    }

    /// Writes dropped, by owner, for the programs numbered at startup.
    pub fn known_drops(&self) -> impl Iterator<Item = (Address, u64)> + '_ {
        self.owners.known_drops()
    }

    /// The writes dropped whose owner has no number.
    pub fn dropped_beyond(&self) -> u64 {
        self.owners.dropped().1
    }

    /// **The bytes its rows and their keys hold from the allocator**: the
    /// chunks of rows, the lists of them and the tables of keys of every
    /// shard. Not the accounts' bytes, nor the shards themselves.
    pub fn row_bytes(&self) -> u64 {
        self.shards.iter().map(|locked| locked.read().bytes()).sum()
    }
}

/// What the store holds, as a module reads it: an account, an absence, or
/// not held.
impl Accounts for Store {
    fn get(&self, key: &Address) -> Held {
        match Store::get(self, key) {
            Got::Present(account, ..) => Held::Present(account),
            Got::Absent(_) => Held::Absent,
            Got::NotHeld => Held::NotHeld,
        }
    }
}

/// **The one writer of a [`Store`].** Every change goes through it, on
/// one thread.
pub struct Writer<'s> {
    pub(crate) store: &'s Store,
    /// Owners' numbers.
    pub(crate) numbers: Numbers,
    /// The balances that wait for their row.
    pub(crate) ring: Ring,
    /// The units: their own rows, the shared rows each wants, how fresh.
    pub(crate) units: Units,
    /// What may be forgotten, by age.
    pub(crate) ages: Ages,
    /// The cutoff while the store forgets down to 90 %.
    pub(crate) episode: Option<u64>,
    /// What the writer's tables and the use stamps were charged at.
    pub(crate) charged: u64,
    /// Units whose latest own write is to be read again from their rows
    /// at the end of the call.
    pub(crate) stale: Vec<u32>,
    /// The units quoted since the last call, as the writer takes them.
    pub(crate) stamped: Vec<u32>,
    /// Entries an admission passed over, its own row's and unit's, filed
    /// back when it ends.
    pub(crate) deferred: Vec<(usize, u64, u64)>,
    /// Whether every shard was looked at for what it no longer needs and
    /// no row was let go since: a look again would give back nothing, as
    /// only a row let go makes a chunk none of whose rows is held.
    pub(crate) bare: bool,
    /// The places of the transactions told ([`Writer::place`]).
    pub(crate) places: crate::order::Places,
    /// The looks at every shard ([`Writer::give_back_all`]).
    #[cfg(test)]
    pub(crate) looks: u32,
    /// What an admission weighed at each step: the rows' part and the free
    /// places; what a test hands the model.
    #[cfg(test)]
    pub(crate) trace: Vec<(u64, u64)>,
    /// What the last admission asked room for, a round of forgetting
    /// each, and the row it kept.
    #[cfg(test)]
    pub(crate) asked: Vec<(u64, Option<RowId>)>,
}

impl<'s> Writer<'s> {
    /// The store it writes, to read.
    pub fn store(&self) -> &'s Store {
        self.store
    }

    /// **Puts an account the chain wrote** (see the [crate](crate) for the
    /// order). `role` is what the account is to the modules, `None` where
    /// no venue claims it. Only a venue's account or a Token-2022 mint
    /// written by the feed can make a row; any other write needs a row
    /// the store holds already. A write of no lamports is the account's
    /// absence at its slot. Room is made by forgetting what is least
    /// fresh ([`Writer::sweep`]).
    pub fn put(&mut self, w: AccountWrite, role: Option<Role>, o: Origin) -> Put {
        let put = self.admit(w, role, o);
        self.settle();
        put
    }

    /// **Puts an account the chain wrote, room made first**: where what
    /// the write adds would take the store over its bound (its bytes, its
    /// row's place, and the most the writer's tables can grow by filing
    /// it), the least fresh are forgotten until it fits, each handed to
    /// `on_evict` first, as a sweep does ([`Writer::sweep`]), however many
    /// it takes, the tables charged as they grow; the account written and,
    /// where it is one unit's own, that unit are not among them. Then the
    /// account is put as [`Writer::put`] puts it. What the store holds,
    /// weighed as [`Store::held`], is never over its bound after an
    /// admission, but where nothing is left to forget: then a new account
    /// is refused, [`Put::Unwanted`], counted ([`Counts::refused`]) and told
    /// to the ledger, which names `store.rows` among the parts that could
    /// not admit; an account held is put all the same, never left stale.
    /// What filing again takes (the units quoted since, a unit an earlier
    /// write made less fresh) waits for the next call's start: an
    /// admission files again what the calls before it left first, so that
    /// what its write takes is worked out on the ages it is filed into.
    pub fn put_room(
        &mut self,
        w: AccountWrite,
        role: Option<Role>,
        o: Origin,
        on_evict: &mut dyn FnMut(Evicted) -> Freed,
    ) -> Put {
        let put = self.admit_room(w, role, o, on_evict);
        self.settle_admitted();
        put
    }

    /// **Puts a token balance a transaction left**, into a row that is
    /// wanted: its amount into the account's bytes, or, for a row awaiting
    /// bytes or an absence of an earlier slot and a balance that moved, an
    /// image of the account (its mint, wallet and amount, initialized,
    /// no lamports) marked partial ([`Store::partial`]). An image stays
    /// until the account is written, or read: a read of the image's own
    /// slot replaces it, as the whole of what the image is a part of.
    ///
    /// A balance for an account not wanted waits, [`Put::Unwanted`]: the
    /// [`WAITING`] latest, in the order they came. When a unit first wants
    /// the account ([`Writer::want`]), those of it no more than
    /// [`WAIT_SLOTS`] behind the head are put, in that order.
    pub fn put_balance(&mut self, b: &BalanceWrite) -> Put {
        let put = self.balance(b);
        self.settle();
        put
    }

    /// **The transaction whose signature begins with `cause` is at `index`
    /// in `slot`**: a write of the feed it made, which carries the cause
    /// and no place, is put at that place, against a balance of the slot
    /// or a write placed so ([`Writer::put`]). Told before its balances.
    pub fn place(&mut self, cause: [u8; 8], slot: u64, index: u32) {
        self.places.tell(cause, slot, index);
        self.charge_tables();
    }

    /// **The account at `key` is not on chain at `slot`**: held as an
    /// absence where the key has a row and nothing of a slot as high.
    pub fn absent(&mut self, key: &Address, slot: u64) {
        self.absence(key, slot);
        self.settle();
    }

    /// **The unit `unit` wants the account at `key`**: its row, awaiting
    /// bytes where the key was not held, joined to the unit. A row wanted
    /// for the first time takes the balances of its account that wait
    /// ([`Writer::put_balance`]).
    pub fn want(&mut self, key: Address, unit: UnitId, class: Class) -> RowId {
        let at = self.wanted(key, unit, class);
        self.settle();
        at
    }

    /// **What wanted the account at `key` in no unit wants it no more**:
    /// its row is let go where it still awaits bytes and no unit holds it
    /// (a read asked for that never came); a row with bytes, one a unit
    /// holds, or a sysvar's stays as it is. A row awaiting bytes that no
    /// unit holds is no sweep's victim (no list of the ages has it): what
    /// wanted it so lets it go. The row is credited to the ledger, not
    /// counted as evicted, and its place is room for the next row of its
    /// shard ([`Store::held`]); its chunk is given back once no row of it
    /// is held and its shard looks.
    pub fn unwant(&mut self, key: &Address) {
        self.let_go_alone(key, State::Awaiting);
    }

    /// **What looked for the accounts of `keys` looks for them no more**:
    /// the row of each that is not on chain, and that no unit holds, is let
    /// go at once, where it would stay until the store is at its bound and
    /// it is the least fresh. One that is on chain, one a unit holds (an
    /// open pool reads it), one awaiting its bytes and a sysvar's stay as
    /// they are. Credited and its place given again as
    /// [`Writer::unwant`] says.
    pub fn forget_absences<'k>(&mut self, keys: impl Iterator<Item = &'k Address>) {
        for key in keys {
            self.let_go_alone(key, State::Absent);
        }
        self.settle();
    }

    /// The row of `key`, in no unit and no sysvar's, let go where it is in
    /// `state`: credited, not counted as evicted.
    fn let_go_alone(&mut self, key: &Address, state: State) {
        let store = self.store;
        let (s, tag) = store.locate(key);
        let mut shard = store.shards[s as usize].write();
        let Some(found) = shard.find(tag, key) else {
            return;
        };
        let row = shard.row(found.place).filter(|row| {
            row.state() == state && row.tenants == 0 && !row.flags.has(Flags::PINNED)
        });
        let Some(seen) = row.map(Seen::of) else {
            return;
        };
        if let Some((class, bucket)) = seen.alone {
            self.ages.unfile(class, bucket, seen.fig);
        }
        let freed = shard.release(found);
        self.bare = false;
        let before = shard.bytes();
        let places = shard.give_back();
        let gone = before.saturating_sub(shard.bytes());
        drop(shard);
        drop(freed);
        store.unwanted_row();
        store.gave_back(gone, places);
    }

    /// The row `at` becomes part of `unit`: shared where another unit has
    /// it too.
    pub fn join(&mut self, at: RowId, unit: UnitId, class: Class) {
        self.joined(at, unit, class);
        self.settle();
    }

    /// The slot lane: the head moves to the highest slot it showed.
    pub fn slot(&mut self, s: &SlotSeen) -> SlotVerdict {
        let verdict = self.store.head.slot(s);
        if verdict.advanced {
            let was = self.ages.bytes();
            self.ages.reach(bucket_of(verdict.head));
            if self.ages.bytes() != was {
                self.settle();
            }
        }
        verdict
    }

    /// A hole in what the feed gave: [`Coverage::covered_since`] moves to
    /// its end, and what is held below it is unverified until the repair
    /// is done ([`Writer::repaired`]).
    pub fn gap(&mut self, g: &Gap) {
        self.store.cover.gap(g);
    }

    /// **The store follows the chain whole to `slot`**: the chain will not
    /// leave it (confirmed), and no write the store missed at or below it
    /// waits to be read. What a save writes ([`Store::settled`]), for a
    /// restart to resume from.
    pub fn settled(&mut self, slot: u64) {
        self.store.head.set_settled(slot);
    }

    /// **Forgets the least fresh once the store is over its bound**, at
    /// most `rows` rows a call, down to 90 % of the bound: whole units, far
    /// arrays, accounts alone and what the follower holds of a unit beside
    /// its rows ([`Writer::state`]), oldest first by buckets of 64 slots
    /// (within a bucket, the last filed first), a far array aging [`FAR_AGES`] times as fast and a state
    /// [`STATE_AGES`] times, a unit as fresh as its latest own write or use
    /// ([`Store::used`]); a state forgotten counts one toward `rows`. Past 100 % a cutoff is read, and
    /// nothing fresher than it goes ([`Store::cutoff`]). Each is handed to
    /// `on_evict` first, with no lock held, then its rows go; an account
    /// shared with another unit stays, the own of the last. The rows counted
    /// are those let go: a unit's last may take a call past `rows`. Nothing
    /// is forgotten while the store is under its bound and was not over it
    /// since it was last under 90 %.
    pub fn sweep(&mut self, rows: u32, on_evict: &mut dyn FnMut(Evicted) -> Freed) -> Swept {
        let swept = self.forget_for(rows, 0, false, None, on_evict);
        self.settle();
        swept
    }

    /// **How old the least fresh of `class` the store files is**, in
    /// slots, by the freshness it is filed at (a state's, its unit's):
    /// `None` where it files none. What a follower reports as the age of
    /// what it holds beside the rows ([`Class::State`]).
    pub fn oldest(&self, class: Class) -> Option<u64> {
        let class = match class {
            // An account shared goes with its units, filed with them.
            Class::Own | Class::Shared => crate::histogram::OWN,
            Class::Far => crate::histogram::FAR,
            Class::State => crate::histogram::STATE,
        };
        self.ages.oldest_of(class, bucket_of(self.store.head()))
    }

    /// **The follower holds `bytes` of `unit` beside its rows**: its state
    /// of the unit's pool, 0 where it holds none. Filed with the unit, as
    /// fresh as it is, in the class of states, which ages [`STATE_AGES`]
    /// times as fast: over the bound a sweep hands it to the follower as
    /// [`Class::State`] before the unit itself, and the follower says what
    /// it freed ([`Freed`]); then the store files nothing of it until it is
    /// told again. The store charges none of it: the bytes are the
    /// follower's own part of the ledger, which the store weighs among the
    /// state tier's ([`Store::held`]). Nothing for a unit numbered past
    /// [`UNITS`](crate::UNITS), nor [`UnitId::NONE`].
    pub fn state(&mut self, unit: UnitId, bytes: u64) {
        self.state_of(unit, bytes);
        self.settle();
    }
}

/// What the store's tests build stores and writes with.
#[cfg(test)]
pub(crate) mod kit {
    use std::sync::Arc;

    use dad_budget::Ledger;
    use dad_source::{AccountWrite, SlotSeen, SlotStatus, WriteOrder};
    use dad_venue::Address;

    use super::{Store, BALANCES, PARTS};

    pub const OWNER: Address = Address::new_from_array([0xEE; 32]);

    pub fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// A store of no limit, its ledger, of 16 shards, owners `OWNER`.
    pub fn store() -> (Store, Arc<Ledger>) {
        let parts = [PARTS[0], PARTS[1], BALANCES];
        let ledger = Arc::new(Ledger::new(None, &parts).unwrap().0);
        (Store::new(ledger.clone(), &[OWNER], 16), ledger)
    }

    /// An account of `OWNER` holding `data`, written at `slot`.
    pub fn write(key: Address, slot: u64, data: &[u8]) -> AccountWrite {
        AccountWrite {
            key,
            owner: OWNER,
            lamports: 1,
            data: data.into(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        }
    }

    pub fn slot(slot: u64) -> SlotSeen {
        SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        }
    }
}

/// **No thread holds two of the store's locks.** Eight readers read
/// every way a reader can (a key, a row, as a module's accounts, the
/// partial flag, every key, the watched inputs, the counts, the bytes)
/// while the writer puts, wants, takes balances, and sweeps a store over
/// its bound. A debug build panics on a thread that takes a lock while it
/// holds one, and a reader that read the store again from within a read
/// would wait on itself behind a waiting writer.
#[cfg(test)]
mod one_lock {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
    use dad_source::BalanceWrite;
    use dad_venue::{Accounts, Role};

    use super::kit::{key, slot, write, OWNER};
    use super::*;

    const BALANCES_BOUND: u64 = WAITING as u64 * size_of::<BalanceWrite>() as u64;

    #[test]
    fn readers_and_the_writer_each_hold_one_lock_at_a_time() {
        let budget = Limit::from_bytes(GIB).unwrap().budget();
        let filler = PartSpec {
            name: "test.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(budget - 40_000 - BALANCES_BOUND),
        };
        let parts = [ROWS, DATA, BALANCES, filler];
        let ledger = Arc::new(Ledger::new(Limit::from_bytes(GIB), &parts).unwrap().0);
        let store = Store::new(ledger, &[OWNER], 8);
        let done = AtomicBool::new(false);
        let keys: Vec<Address> = (0..=255).map(key).collect();
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        for k in &keys {
                            if let Got::Present(_, _, at) = store.get(k) {
                                store.get_at(at, k);
                            }
                            Accounts::get(&store, k);
                            store.partial(k);
                        }
                        store.keys();
                        let _ = (store.clock(), store.rent(), store.coverage(), store.head());
                        let _ = (store.counts(), store.row_bytes(), store.dropped_beyond());
                    }
                });
            }
            let mut w = store.writer().unwrap();
            for n in 0..20_000u64 {
                let k = keys[(n * 7 % 256) as usize];
                w.slot(&slot(100 + n / 8));
                match n % 5 {
                    0 => {
                        w.put(
                            write(k, 100 + n / 8, &[1; 165]),
                            Some(Role::Pool),
                            Origin::Feed,
                        );
                    }
                    1 => {
                        w.want(k, UnitId((n % 40) as u32), Class::Own);
                    }
                    2 => {
                        w.put_balance(&BalanceWrite {
                            account: k,
                            mint: k,
                            wallet: k,
                            token_program: OWNER,
                            amount: n,
                            before: None,
                            slot: 100 + n / 8,
                            tx_index: 0,
                        });
                    }
                    3 => w.absent(&k, 100 + n / 8),
                    _ => {
                        w.sweep(64, &mut |_| Freed::NOTHING);
                    }
                }
            }
            done.store(true, Ordering::Relaxed);
        });
        assert!(store.ledger.report().part("store.rows").unwrap().evicted > 0);
    }
}

/// **The store equals its model**, call by call, on sequences drawn from
/// a seed. Compared directly: each call's answer (a put's kind, and what
/// the row it names reads as: the account, its owner, lamports and slot,
/// or the absence), the row a want gives, each slot's verdict, each
/// sweep's victims in order and what it freed, each victim being one the
/// model says may go at that point, one of the oldest; after an admission,
/// the store under its bound but where the model has nothing left to
/// forget; and at intervals
/// every key's answer and its row's, whether it is partial, the keys
/// held, the head, the clock, the rent, the coverage, every count (drops
/// by owner among them), every figure of the ledger, what may be
/// forgotten by class and bucket, and the rows' part against a recount of
/// the store's structures. What a row is to the units (wanted, its class,
/// its units), where a write came from, a balance's place and the
/// balances that wait are not read: they are held through what they
/// change, the answers, the victims, the ages and the ledger. The model is
/// told, after each call, what the store's structures weigh and how many
/// places wait to be given again, which a map does not have.
/// Each test draws its own mix (a key space, a bound, how often it
/// sweeps, how many writes far behind the head, up to past the window of
/// ages, and whether its ledger declares the store's fixed part, as a
/// router's does, the one that sweeps seldom); together they put ten
/// million writes in an optimized build, a twentieth of that in a debug
/// one.
#[cfg(test)]
mod equal {
    use std::sync::Arc;

    use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
    use dad_source::{AccountWrite, BalanceWrite, Gap, GapCause, SlotSeen, SlotStatus, WriteOrder};
    use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
    use dad_venue::{Account, Address, Role};

    use super::*;
    use crate::model::Model;

    /// splitmix64.
    struct Draw(u64);

    impl Draw {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next() % n.max(1)
        }

        /// True `percent` times in a hundred.
        fn odds(&mut self, percent: u64) -> bool {
            self.below(100) < percent
        }
    }

    fn address(seed: u64, n: u64) -> Address {
        let mut d = Draw(seed ^ n.wrapping_mul(0x2545_f491_4f6c_dd1d));
        let mut k = [0u8; 32];
        for word in k.chunks_mut(8) {
            word.copy_from_slice(&d.next().to_le_bytes());
        }
        Address::new_from_array(k)
    }

    /// One sequence's mix.
    #[derive(Clone, Copy)]
    struct Mix {
        seed: u64,
        keys: u64,
        units: u64,
        /// The state tier's room in bytes; `None`: no limit.
        state: Option<u64>,
        /// Sweeps in a thousand calls.
        sweeps: u64,
        writes: u64,
        /// Calls between two comparisons of everything.
        every: u64,
        /// Whether the slot lane speaks before the first write.
        head: bool,
        /// Slots in a thousand drawn far behind the head: a thousand slots
        /// to past the ages' window.
        far: u64,
        /// Whether its ledger declares the store's fixed part
        /// ([`SHARDS`]), as a router's does.
        fixed: bool,
    }

    /// A read's answer without its row's number, which each side gives
    /// its own way.
    #[derive(Debug, PartialEq, Eq)]
    enum Seen {
        Present(Account, u64),
        Absent(u64),
        NotHeld,
    }

    fn seen(got: Got) -> Seen {
        match got {
            Got::Present(account, slot, _) => Seen::Present(account, slot),
            Got::Absent(slot) => Seen::Absent(slot),
            Got::NotHeld => Seen::NotHeld,
        }
    }

    /// The part a follower's states are, as the harness charges them.
    const STATES: PartSpec = PartSpec {
        name: "test.states",
        tier: Tier::State,
        bound: Bound::Rest,
    };

    /// A ledger of the store's parts, its state tier `state` bytes; with
    /// the store's fixed part where `fixed`.
    fn ledger(state: Option<u64>, fixed: bool) -> Arc<Ledger> {
        let mut parts = vec![ROWS, DATA, BALANCES, STATES];
        let mut others = BALANCES_BOUND;
        if fixed {
            parts.push(SHARDS);
            others += RowId::SHARDS as u64 * crate::slab::FIRST_BYTES;
        }
        let limit = state.map(|state| {
            let budget = Limit::from_bytes(GIB).unwrap().budget();
            parts.push(PartSpec {
                name: "test.filler",
                tier: Tier::Fixed,
                bound: Bound::Bytes(budget - others - state),
            });
            Limit::from_bytes(GIB).unwrap()
        });
        Arc::new(Ledger::new(limit, &parts).unwrap().0)
    }

    const BALANCES_BOUND: u64 = WAITING as u64 * size_of::<BalanceWrite>() as u64;

    struct Pair<'s> {
        store: &'s Store,
        w: Writer<'s>,
        model: Model,
        ledgers: (Arc<Ledger>, Arc<Ledger>),
        keys: Vec<Address>,
        owners: Vec<Address>,
        draw: Draw,
        mix: Mix,
        step: u64,
        head: u64,
        /// The units wanted so far: those a quote may stamp.
        units: Vec<UnitId>,
        /// What a follower holds of each unit beside its rows, as each
        /// side's follower holds it: charged to `test.states` of its
        /// ledger, credited when the side forgets it.
        states: (Follows, Follows),
    }

    /// A follower's states, as the harness keeps them for one side.
    #[derive(Clone, Default)]
    struct Follows {
        ledger: Option<Arc<Ledger>>,
        bytes: BTreeMap<UnitId, u64>,
    }

    impl Follows {
        fn part(&self) -> Option<(&Ledger, PartId)> {
            let ledger = self.ledger.as_deref()?;
            Some((ledger, ledger.part(STATES.name)?))
        }

        /// The follower now holds `bytes` of `unit`.
        fn hold(&mut self, unit: UnitId, bytes: u64) {
            let was = self.bytes.remove(&unit).unwrap_or(0);
            if let Some((ledger, part)) = self.part() {
                ledger.credit(part, u32::from(was > 0), was);
                ledger.charge(part, u32::from(bytes > 0), bytes);
            }
            if bytes > 0 {
                self.bytes.insert(unit, bytes);
            }
        }

        /// The side forgot `v`: a state, or a unit with its state.
        fn evicted(&mut self, v: &Evicted) -> Freed {
            if v.unit == UnitId::NONE || v.class == Class::Far {
                return Freed { bytes: 1 };
            }
            let was = self.bytes.remove(&v.unit).unwrap_or(0);
            if let Some((ledger, part)) = self.part() {
                ledger.credit(part, u32::from(was > 0), was);
            }
            Freed { bytes: 1 + was }
        }
    }

    impl Pair<'_> {
        fn key(&mut self) -> Address {
            match self.draw.below(40) {
                0 => CLOCK_SYSVAR,
                1 => RENT_SYSVAR,
                _ => self.keys[self.draw.below(self.keys.len() as u64) as usize],
            }
        }

        fn slot(&mut self) -> u64 {
            if self.mix.far > 0 && self.draw.below(1_000) < self.mix.far {
                return self.head.saturating_sub(1_000 + self.draw.below(2_400_000));
            }
            match self.draw.below(100) {
                0 => self.head + AHEAD + 1 + self.draw.below(3),
                1 => self.head + AHEAD,
                2..=9 => self.head.saturating_sub(3 + self.draw.below(300)),
                _ => (self.head + self.draw.below(4)).saturating_sub(2),
            }
        }

        fn data(&mut self, key: &Address, slot: u64) -> Vec<u8> {
            if *key == CLOCK_SYSVAR && self.draw.odds(90) {
                let mut clock = vec![0u8; 40];
                let at = slot.saturating_sub(self.draw.below(300));
                clock[..8].copy_from_slice(&at.to_le_bytes());
                clock[16..24].copy_from_slice(&(at / 432_000).to_le_bytes());
                clock[32..40].copy_from_slice(&(at as i64).to_le_bytes());
                return clock;
            }
            if *key == RENT_SYSVAR && self.draw.odds(90) {
                let mut rent = [3_480u64, 3_481, 6_960, 1][self.draw.below(4) as usize]
                    .to_le_bytes()
                    .to_vec();
                let threshold = [2.0f64, 1.0, 1.5][self.draw.below(3) as usize];
                rent.extend_from_slice(&threshold.to_le_bytes());
                rent.push(50);
                return rent;
            }
            let len = [0usize, 8, 72, 165, 165, 300][self.draw.below(6) as usize];
            vec![self.draw.below(256) as u8; len]
        }

        fn write(&mut self) -> AccountWrite {
            let key = self.key();
            let slot = self.slot();
            let session = self.draw.below(3) as u16;
            let order = WriteOrder::new(session, self.draw.below(6)).unwrap_or(WriteOrder::UNKNOWN);
            let data = self.data(&key, slot);
            AccountWrite {
                key,
                owner: self.owners[self.draw.below(self.owners.len() as u64) as usize],
                lamports: if self.draw.odds(6) {
                    0
                } else {
                    1 + self.draw.below(3)
                },
                data: data.into(),
                slot,
                order,
                cause: self.draw.odds(30).then(|| [self.draw.below(3) as u8; 8]),
            }
        }

        fn balance(&mut self) -> BalanceWrite {
            let amount = self.draw.below(4);
            BalanceWrite {
                account: self.key(),
                mint: self.keys[self.draw.below(3) as usize],
                wallet: self.keys[3 + self.draw.below(3) as usize],
                token_program: self.owners[self.draw.below(self.owners.len() as u64) as usize],
                amount,
                before: match self.draw.below(3) {
                    0 => None,
                    1 => Some(amount),
                    _ => Some(amount + 1),
                },
                slot: self.slot(),
                tx_index: self.draw.below(5) as u32,
            }
        }

        fn unit(&mut self) -> UnitId {
            if self.draw.odds(5) {
                UnitId::NONE
            } else {
                UnitId(self.draw.below(self.mix.units) as u32)
            }
        }

        fn class(&mut self) -> Class {
            [Class::Own, Class::Own, Class::Far, Class::Shared][self.draw.below(4) as usize]
        }

        fn fail(&self, what: &str) -> String {
            format!("seed {:#x}, call {}: {what}", self.mix.seed, self.step)
        }

        /// The model told what the store's structures weigh.
        fn sync(&mut self) {
            let rows = self.ledgers.0.report().parts[0].bytes;
            self.model.structure(rows, self.store.free_places());
        }

        /// Both rows `at` answer for `key` as their sides do.
        fn rows_agree(&self, real: RowId, model: RowId, key: &Address) {
            assert_eq!(
                (real == RowId::NONE, seen(self.store.get_at(real, key))),
                (model == RowId::NONE, seen(self.model.get_at(model, key))),
                "{}",
                self.fail("a row's answer")
            );
        }

        fn puts_agree(&self, real: Put, model: Put, key: &Address) {
            let kind = |p: Put| std::mem::discriminant(&p);
            assert_eq!(
                kind(real),
                kind(model),
                "{}",
                self.fail(&format!("{real:?} {model:?}"))
            );
            if let (Some(a), Some(b)) = (real.row(), model.row()) {
                self.rows_agree(a, b, key);
            }
        }

        /// A put with room made first, to both sides: what the store asked
        /// room for and weighed at each step handed to the model, which
        /// works out what goes; each victim compared, in order.
        fn put_room(&mut self, w: AccountWrite, role: Option<Role>, o: Origin) -> (Put, Put) {
            let key = w.key;
            let mut a = Vec::new();
            let (mut real_states, mut model_states) = (
                std::mem::take(&mut self.states.0),
                std::mem::take(&mut self.states.1),
            );
            let real = self.w.put_room(w.clone(), role, o, &mut |v| {
                a.push(v);
                real_states.evicted(&v)
            });
            let asked: Vec<(u64, Option<Address>)> = (self.w.asked.iter())
                .map(|&(cost, kept)| (cost, kept.map(|_| key)))
                .collect();
            let trace = std::mem::take(&mut self.w.trace);
            let (mut b, mut next, mut past) = (Vec::new(), 0, false);
            let model = self.model.put_room(
                w,
                role,
                o,
                &asked,
                &trace,
                &mut |may| {
                    let Some(went) = a.get(next) else {
                        past = true;
                        return None;
                    };
                    next += 1;
                    may.iter().position(|v| v == went)
                },
                &mut |v| {
                    b.push(v);
                    model_states.evicted(&v)
                },
            );
            self.states = (real_states, model_states);
            assert_eq!((&a, false), (&b, past), "{}", self.fail("a put's room"));
            // An admission (a row changed, or room asked for) leaves the
            // store under its bound, but where nothing is left to forget.
            if let (Some(bound), true) = (self.w.bound(), real.changed() || !asked.is_empty()) {
                let held = self.store.held();
                assert!(
                    held <= bound || !self.model.may_forget(&key),
                    "{}",
                    self.fail(&format!(
                        "over its bound after an admission: {held} of {bound}"
                    ))
                );
            }
            (real, model)
        }

        /// One call, drawn, to both sides; its answers compared.
        fn call(&mut self) -> bool {
            self.step += 1;
            let roll = self.draw.below(1_000);
            if roll < self.mix.sweeps {
                let rows = [1, 2, 3, 4_096][self.draw.below(4) as usize];
                let (mut a, mut b) = (Vec::new(), Vec::new());
                let (mut real_states, mut model_states) = (
                    std::mem::take(&mut self.states.0),
                    std::mem::take(&mut self.states.1),
                );
                self.w.trace.clear();
                let real = self.w.sweep(rows, &mut |v| {
                    a.push(v);
                    real_states.evicted(&v)
                });
                let trace = std::mem::take(&mut self.w.trace);
                let (mut next, mut past) = (0, false);
                let model = self.model.sweep(
                    rows,
                    &trace,
                    &mut |may| {
                        let Some(went) = a.get(next) else {
                            past = true;
                            return None;
                        };
                        next += 1;
                        may.iter().position(|v| v == went)
                    },
                    &mut |v| {
                        b.push(v);
                        model_states.evicted(&v)
                    },
                );
                self.states = (real_states, model_states);
                assert_eq!(
                    (real, &a, false),
                    (model, &b, past),
                    "{}",
                    self.fail("a sweep")
                );
                return false;
            }
            match roll % 100 {
                0..=33 => {
                    let w = self.write();
                    let (key, role) = (w.key, self.draw.odds(40).then_some(Role::Pool));
                    let origin = match self.draw.below(20) {
                        0..=1 => Origin::Read,
                        2 => Origin::Snapshot,
                        3 => Origin::Balance,
                        _ => Origin::Feed,
                    };
                    if self.draw.odds(50) {
                        let (real, model) = self.put_room(w, role, origin);
                        self.puts_agree(real, model, &key);
                    } else {
                        let real = self.w.put(w.clone(), role, origin);
                        let model = self.model.put(w, role, origin);
                        self.puts_agree(real, model, &key);
                    }
                }
                34..=40 => {
                    let w = self.write();
                    let key = w.key;
                    let real = self.w.put(w.clone(), None, Origin::Read);
                    let model = self.model.put(w, None, Origin::Read);
                    self.puts_agree(real, model, &key);
                }
                41..=60 => {
                    if self.draw.odds(30) {
                        let cause = [self.draw.below(3) as u8; 8];
                        let (slot, index) = (self.slot(), self.draw.below(5) as u32);
                        self.w.place(cause, slot, index);
                        self.model.place(cause, slot, index);
                    }
                    let b = self.balance();
                    let real = self.w.put_balance(&b);
                    let model = self.model.put_balance(&b);
                    self.puts_agree(real, model, &b.account);
                }
                64 => {
                    let key = self.key();
                    if self.draw.odds(50) {
                        self.w.unwant(&key);
                        self.model.unwant(&key);
                    } else {
                        self.w.forget_absences([key].iter());
                        self.model.forget_absence(&key);
                    }
                    assert_eq!(
                        seen(self.store.get(&key)),
                        seen(self.model.get(&key)),
                        "{}",
                        self.fail("an unwant")
                    );
                }
                61..=63 => {
                    let (key, slot) = (self.key(), self.slot());
                    self.w.absent(&key, slot);
                    self.model.absent(&key, slot);
                    assert_eq!(
                        seen(self.store.get(&key)),
                        seen(self.model.get(&key)),
                        "{}",
                        self.fail("an absence")
                    );
                }
                65..=79 => {
                    let (key, unit, class) = (self.key(), self.unit(), self.class());
                    if unit != UnitId::NONE && !self.units.contains(&unit) {
                        self.units.push(unit);
                    }
                    let real = self.w.want(key, unit, class);
                    let model = self.model.want(key, unit, class);
                    self.rows_agree(real, model, &key);
                    return false;
                }
                80..=81 if !self.units.is_empty() => {
                    // A follower's state of a unit: held, grown, let go.
                    let unit = self.units[self.draw.below(self.units.len() as u64) as usize];
                    let bytes = [0, 40, 300, 2_000][self.draw.below(4) as usize];
                    self.states.0.hold(unit, bytes);
                    self.states.1.hold(unit, bytes);
                    self.w.state(unit, bytes);
                    self.model.state(unit, bytes);
                    return false;
                }
                83..=84 if !self.units.is_empty() => {
                    let unit = self.units[self.draw.below(self.units.len() as u64) as usize];
                    let real = self.store.used(unit);
                    let model = self.model.used(unit);
                    assert_eq!(real, model, "{}", self.fail("a quote's stamp"));
                    // What the writer takes at its next call, taken now.
                    self.w.settle();
                    return false;
                }
                80..=84 => {
                    let (key, unit, class) = (self.key(), self.unit(), self.class());
                    if let (Got::Present(_, _, a), Got::Present(_, _, b)) =
                        (self.store.get(&key), self.model.get(&key))
                    {
                        self.w.join(a, unit, class);
                        self.model.join(b, unit, class);
                    }
                    return false;
                }
                85..=97 => {
                    let status = match self.draw.below(20) {
                        0 => SlotStatus::Dead,
                        1 => SlotStatus::Confirmed,
                        _ => SlotStatus::Processed,
                    };
                    let slot = (self.head + self.draw.below(3)).saturating_sub(1);
                    let s = SlotSeen {
                        slot,
                        parent: None,
                        status,
                    };
                    let real = self.w.slot(&s);
                    let model = self.model.slot(&s);
                    assert_eq!(real, model, "{}", self.fail("a slot"));
                    self.head = real.head;
                    return false;
                }
                _ => {
                    let last = self.head.saturating_sub(self.draw.below(10));
                    let g = Gap {
                        last,
                        resume: last + self.draw.below(20),
                        cause: GapCause::Detached,
                    };
                    self.w.gap(&g);
                    self.model.gap(&g);
                    return false;
                }
            }
            true
        }

        /// Everything either side holds, counts and charged.
        fn agree(&mut self) {
            // What an admission leaves to be filed again, filed.
            self.w.settle();
            self.sync();
            for key in self.keys.iter().chain(&[CLOCK_SYSVAR, RENT_SYSVAR]) {
                let real = self.store.get(key);
                assert_eq!(
                    seen(real.clone()),
                    seen(self.model.get(key)),
                    "{}",
                    self.fail("a key")
                );
                if let Got::Present(_, _, at) = real {
                    assert_eq!(seen(self.store.get_at(at, key)), seen(self.store.get(key)));
                }
                assert_eq!(
                    self.store.partial(key),
                    self.model.partial(key),
                    "{}",
                    self.fail("partial")
                );
            }
            assert_eq!(
                self.store.keys(),
                self.model.keys(),
                "{}",
                self.fail("keys")
            );
            assert_eq!(
                (
                    self.store.head(),
                    self.store.clock(),
                    self.store.rent(),
                    self.store.coverage()
                ),
                (
                    self.model.head(),
                    self.model.clock(),
                    self.model.rent(),
                    self.model.coverage()
                ),
                "{}",
                self.fail("head, clock, rent, coverage")
            );
            assert_eq!(
                &self.store.counts(),
                self.model.counts(),
                "{}",
                self.fail("counts")
            );
            let (a, b) = (self.ledgers.0.report(), self.ledgers.1.report());
            for (a, b) in a.parts.iter().zip(&b.parts) {
                // The shards' first structures, which a map has not: the
                // store's, a shard an entry; the model's, nothing.
                if a.name == SHARDS.name {
                    let shards = self.store.shards.len() as u64;
                    assert_eq!(
                        ((a.entries, a.bytes), (b.entries, b.bytes)),
                        ((shards, shards * crate::slab::FIRST_BYTES), (0, 0)),
                        "{}",
                        self.fail(a.name)
                    );
                    continue;
                }
                assert_eq!(
                    (a.entries, a.bytes, a.evicted, a.evicted_bytes, a.refused),
                    (b.entries, b.bytes, b.evicted, b.evicted_bytes, b.refused),
                    "{}",
                    self.fail(a.name)
                );
            }
            assert_eq!(
                a.parts[0].bytes,
                self.w.structure_bytes(),
                "{}",
                self.fail("the rows' part and a recount of the structures")
            );
            assert_eq!(
                self.w.ages.view(),
                self.model.ages(),
                "{}",
                self.fail("what may be forgotten, by age")
            );
            assert_eq!(
                self.store.held(),
                self.model.held(),
                "{}",
                self.fail("held")
            );
        }
    }

    /// Runs `mix` through both sides; the writes it put.
    fn run(mix: Mix) -> u64 {
        run_with(mix, None)
    }

    /// Runs `mix` through both sides, the store's keys laid by the hash
    /// `secret` keys where there is one (else the store draws its own, as
    /// it does in a router, and they lie elsewhere at each run); the
    /// writes it put.
    fn run_with(mix: Mix, secret: Option<[u64; 5]>) -> u64 {
        let ledgers = (ledger(mix.state, mix.fixed), ledger(mix.state, mix.fixed));
        let owners: Vec<Address> = (0..6).map(|n| address(mix.seed ^ 0x0e, n)).collect();
        let store = match secret {
            Some(secret) => Store::with_secret(ledgers.0.clone(), &owners[..3], 4, secret),
            None => Store::new(ledgers.0.clone(), &owners[..3], 4),
        };
        let model = Model::new(ledgers.1.clone(), &owners[..3], 4);
        let w = store.writer().expect("the writer");
        let mut pair = Pair {
            store: &store,
            w,
            model,
            ledgers,
            keys: (0..mix.keys).map(|n| address(mix.seed, n)).collect(),
            owners,
            draw: Draw(mix.seed),
            mix,
            step: 0,
            head: 10_000_000,
            units: Vec::new(),
            states: (Follows::default(), Follows::default()),
        };
        pair.states.0.ledger = Some(pair.ledgers.0.clone());
        pair.states.1.ledger = Some(pair.ledgers.1.clone());
        let first = SlotSeen {
            slot: pair.head,
            parent: None,
            status: SlotStatus::Processed,
        };
        if mix.head {
            assert_eq!(pair.w.slot(&first), pair.model.slot(&first));
        }
        pair.sync();
        let mut writes = 0;
        while writes < mix.writes {
            writes += u64::from(pair.call());
            pair.sync();
            if pair.step.is_multiple_of(mix.every) {
                pair.agree();
            }
        }
        pair.agree();
        writes
    }

    /// The writes a test puts: an optimized build puts twenty times as
    /// many as a debug one.
    fn writes(n: u64) -> u64 {
        if cfg!(debug_assertions) {
            n / 20
        } else {
            n
        }
    }

    #[test]
    fn equal_to_the_model_unbounded_on_a_small_key_space() {
        let mix = Mix {
            seed: 0xa11c_e5ee_d001,
            keys: 48,
            units: 6,
            state: None,
            sweeps: 5,
            writes: writes(3_000_000),
            every: 512,
            head: false,
            far: 20,
            fixed: false,
        };
        assert_eq!(run(mix), mix.writes);
    }

    /// A bound of 60,000 bytes over 160 keys, swept six times in a
    /// hundred calls, `far` slots in a thousand far behind the head.
    fn sweeps_often(writes: u64, far: u64) -> Mix {
        Mix {
            seed: 0xb0b0_5eed_0002,
            keys: 160,
            units: 12,
            state: Some(60_000),
            sweeps: 60,
            writes,
            every: 512,
            head: true,
            far,
            fixed: false,
        }
    }

    #[test]
    fn equal_to_the_model_on_a_bound_that_sweeps_often() {
        let mix = sweeps_often(writes(2_500_000), 20);
        assert_eq!(run(mix), mix.writes);
    }

    /// **The store equals its model wherever its keys lie**: the mix that
    /// sweeps often, its first 50,000 writes, on a store whose hash is
    /// keyed by a chosen secret, the same at every run, where a store of
    /// its own draws one. What a shard's tables weigh, and so whether the
    /// store is over its bound at a given call, follows where the keys lie.
    /// The secret lays them so that at call 74,577 the store is over its
    /// bound when the `Clock` sysvar is read with room made first: a sysvar
    /// is no unit's, so no unit is kept for it (red: the model let a unit
    /// that asked for the sysvar into its row, and kept that unit for the
    /// write, where the store forgot it).
    #[test]
    fn equal_to_the_model_wherever_its_keys_lie() {
        let secret = [
            0xa836_d62a_3d83_ae1f,
            0x8b4c_a3ef_bd9e_6318,
            0x3efa_816f_4343_a243,
            0x113a_a8d9_1318_2c8f,
            0xce59_df69_9622_6394,
        ];
        let mix = sweeps_often(50_000, 0);
        assert_eq!(run_with(mix, Some(secret)), mix.writes);
    }

    /// **A sysvar read with room made first keeps no unit**, the `Clock`
    /// and the `Rent` alike: unit 3 asks for the sysvar and holds the
    /// oldest account; accounts alone written at the head take the store
    /// over its bound; then the sysvar is read with room made first. The
    /// store forgets unit 3 first, and the model, told the same calls,
    /// forgets the same, in the same order, and holds the same after
    /// (red: the model let unit 3 into the sysvar's row, kept it for the
    /// sysvar's write, and offered only what is fresher).
    #[test]
    fn a_sysvar_read_with_room_made_first_keeps_no_unit() {
        let head: u64 = 10_000_000;
        for (sysvar, data) in [
            (CLOCK_SYSVAR, {
                let mut clock = vec![0u8; 40];
                clock[..8].copy_from_slice(&head.to_le_bytes());
                clock
            }),
            (RENT_SYSVAR, {
                let mut rent = 3_480u64.to_le_bytes().to_vec();
                rent.extend_from_slice(&2.0f64.to_le_bytes());
                rent.push(50);
                rent
            }),
        ] {
            let mix = sweeps_often(0, 0);
            let ledgers = (ledger(mix.state, mix.fixed), ledger(mix.state, mix.fixed));
            let owners: Vec<Address> = (0..6).map(|n| address(mix.seed ^ 0x0e, n)).collect();
            let store = Store::with_secret(ledgers.0.clone(), &owners[..3], 4, [1, 2, 3, 4, 5]);
            let model = Model::new(ledgers.1.clone(), &owners[..3], 4);
            let mut pair = Pair {
                store: &store,
                w: store.writer().expect("the writer"),
                model,
                ledgers,
                keys: (0..20).map(|n| address(mix.seed, n)).collect(),
                owners,
                draw: Draw(mix.seed),
                mix,
                step: 0,
                head,
                units: Vec::new(),
                states: (Follows::default(), Follows::default()),
            };
            let at = |key: Address, slot: u64, data: &[u8], owner: Address| AccountWrite {
                key,
                owner,
                lamports: 1,
                data: data.into(),
                slot,
                order: WriteOrder::UNKNOWN,
                cause: None,
            };
            let first = SlotSeen {
                slot: head,
                parent: None,
                status: SlotStatus::Processed,
            };
            assert_eq!(pair.w.slot(&first), pair.model.slot(&first));
            pair.sync();
            let (pool, owner) = (pair.keys[0], pair.owners[0]);
            for key in [pool, sysvar] {
                pair.step += 1;
                let real = pair.w.want(key, UnitId(3), Class::Own);
                let model = pair.model.want(key, UnitId(3), Class::Own);
                pair.rows_agree(real, model, &key);
                pair.sync();
            }
            let mut writes = vec![(pool, head - 5_000)];
            writes.extend(pair.keys[1..].iter().map(|k| (*k, head)));
            for (key, slot) in writes {
                pair.step += 1;
                let w = at(key, slot, &[7; 4_000], owner);
                let real = pair.w.put(w.clone(), Some(Role::Pool), Origin::Feed);
                let model = pair.model.put(w, Some(Role::Pool), Origin::Feed);
                pair.puts_agree(real, model, &key);
                pair.sync();
            }
            let bound = pair.w.bound().expect("a bound");
            assert!(store.held() > bound, "{} not over {bound}", store.held());
            pair.step += 1;
            let w = at(sysvar, head, &data, owner);
            let (real, model) = pair.put_room(w, None, Origin::Read);
            pair.puts_agree(real, model, &sysvar);
            pair.sync();
            assert!(store.held() <= bound, "{} over {bound}", store.held());
            assert_eq!(seen(store.get(&pool)), Seen::NotHeld, "unit 3 went");
            pair.agree();
        }
    }

    #[test]
    fn equal_to_the_model_on_a_bound_that_sweeps_seldom() {
        let mix = Mix {
            seed: 0xc0ff_ee00_0003,
            keys: 400,
            units: 40,
            state: Some(110_000),
            sweeps: 8,
            writes: writes(2_500_000),
            every: 512,
            head: true,
            far: 20,
            fixed: true,
        };
        assert_eq!(run(mix), mix.writes);
    }

    #[test]
    fn equal_to_the_model_on_a_wide_key_space() {
        let mix = Mix {
            seed: 0xd00d_5eed_0004,
            keys: 6_000,
            units: 300,
            state: Some(1_150_000),
            sweeps: 1,
            writes: writes(2_000_000),
            every: 8_192,
            head: true,
            far: 5,
            fixed: false,
        };
        assert_eq!(run(mix), mix.writes);
    }

    /// **An admission's cutoff is the model's too**: the store and the model
    /// are told the same calls (as in the store's own test of it): unit 7
    /// holds forty accounts written 100 buckets back, the oldest; a hundred
    /// accounts alone are written at the head, under 90 % of a bound of a
    /// mebibyte; then one of unit 7's accounts grows by 480,000 bytes, with
    /// room made first. Both read the cutoff without unit 7, forget the
    /// same accounts alone in the same order, and hold the same after; the
    /// store is under its bound (red: the model's cutoff read with unit 7
    /// in it, nothing that old but unit 7, the model forgetting nothing
    /// where the store forgot).
    #[test]
    fn an_admissions_cutoff_is_the_models_too() {
        let head: u64 = 3_000_000;
        let mix = Mix {
            seed: 0x0c07_0ff5,
            keys: 140,
            units: 8,
            state: Some(1 << 20),
            sweeps: 0,
            writes: 0,
            every: 1,
            head: true,
            far: 0,
            fixed: false,
        };
        let ledgers = (ledger(mix.state, mix.fixed), ledger(mix.state, mix.fixed));
        let owners: Vec<Address> = (0..6).map(|n| address(mix.seed ^ 0x0e, n)).collect();
        let store = Store::with_secret(ledgers.0.clone(), &owners[..3], 4, [1, 2, 3, 4, 5]);
        let model = Model::new(ledgers.1.clone(), &owners[..3], 4);
        let mut pair = Pair {
            store: &store,
            w: store.writer().expect("the writer"),
            model,
            ledgers,
            keys: (0..mix.keys).map(|n| address(mix.seed, n)).collect(),
            owners,
            draw: Draw(mix.seed),
            mix,
            step: 0,
            head,
            units: Vec::new(),
            states: (Follows::default(), Follows::default()),
        };
        let owner = pair.owners[0];
        let at = |key: Address, slot: u64, len: usize| AccountWrite {
            key,
            owner,
            lamports: 1,
            data: vec![2; len].into(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        let first = SlotSeen {
            slot: head,
            parent: None,
            status: SlotStatus::Processed,
        };
        assert_eq!(pair.w.slot(&first), pair.model.slot(&first));
        pair.sync();
        let keys = pair.keys.clone();
        for (n, key) in keys.iter().enumerate() {
            pair.step += 1;
            let (slot, role) = if n < 40 {
                let real = pair.w.want(*key, UnitId(7), Class::Own);
                let model = pair.model.want(*key, UnitId(7), Class::Own);
                pair.rows_agree(real, model, key);
                (head - 6_400, None)
            } else {
                (head, Some(Role::Pool))
            };
            let real = pair.w.put(at(*key, slot, 4_000), role, Origin::Feed);
            let model = pair.model.put(at(*key, slot, 4_000), role, Origin::Feed);
            pair.puts_agree(real, model, key);
            pair.sync();
        }
        let bound = pair.w.bound().expect("a bound");
        assert!(store.held() * 100 < bound * 90);
        pair.step += 1;
        let (real, model) = pair.put_room(at(keys[0], head - 6_400, 480_000), None, Origin::Feed);
        pair.puts_agree(real, model, &keys[0]);
        pair.sync();
        assert!(matches!(real, Put::Replaced(_)), "{real:?}");
        assert!(
            store.held() <= bound,
            "{} over {bound}",
            store.held() - bound
        );
        pair.agree();
    }
}

/// **A row wanted in no unit, its read never come, is let go by what
/// wanted it** ([`Writer::unwant`]); a row with bytes, one a unit holds,
/// and a sysvar's stay. The model does the same.
#[cfg(test)]
mod unwant {
    use super::kit::{key, store, write};
    use super::*;
    use crate::model::Model;

    #[test]
    fn a_row_awaiting_bytes_that_no_unit_holds_is_let_go() {
        let (store, ledger) = store();
        let theirs = Arc::new(
            Ledger::new(None, &[PARTS[0], PARTS[1], BALANCES])
                .unwrap()
                .0,
        );
        let mut model = Model::new(theirs.clone(), &[kit::OWNER], 16);
        // The rows' part: its rows, its bytes, the rows it evicted.
        let rows = |ledger: &Ledger| {
            let part = &ledger.report().parts[0];
            (part.entries, part.bytes, part.evicted)
        };
        let mut w = store.writer().unwrap();
        let (start, ..) = rows(&ledger);
        // Awaiting, no unit: let go, credited, its place free and still
        // held: the allocator holds it for the next row.
        w.want(key(1), UnitId::NONE, Class::Own);
        model.want(key(1), UnitId::NONE, Class::Own);
        let (wanted, bytes, _) = rows(&ledger);
        assert_eq!(wanted, start + 1);
        let (free, held) = (store.free_places(), store.held());
        w.unwant(&key(1));
        model.unwant(&key(1));
        assert_eq!(rows(&ledger), (start, bytes, 0));
        assert_eq!((rows(&theirs).0, rows(&theirs).2), (start, 0));
        assert_eq!((store.free_places(), store.held()), (free + 1, held));
        assert!(matches!(store.get(&key(1)), Got::NotHeld));
        assert!(matches!(model.get(&key(1)), Got::NotHeld));
        // Wanted again, a row again, in the place let go: nothing more
        // from the allocator.
        w.want(key(1), UnitId::NONE, Class::Own);
        assert_eq!(rows(&ledger), (wanted, bytes, 0));
        assert_eq!((store.free_places(), store.held()), (free, held));
        // Read absent, held by a unit, a sysvar: they stay.
        w.want(key(2), UnitId::NONE, Class::Own);
        w.absent(&key(2), 10);
        w.want(key(3), UnitId(7), Class::Own);
        w.put(write(key(4), 10, &[1]), Some(Role::Pool), Origin::Feed);
        let kept = (rows(&ledger), store.free_places());
        for k in [key(2), key(3), key(4), dad_token::address::CLOCK_SYSVAR] {
            w.unwant(&k);
        }
        assert_eq!((rows(&ledger), store.free_places()), kept);
        assert!(matches!(store.get(&key(2)), Got::Absent(10)));
        assert!(matches!(store.get(&key(4)), Got::Present(..)));
    }
}
