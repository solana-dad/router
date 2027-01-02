//! **Forgetting pools**: far arrays, then states, then pools, each had
//! again as cheaply as it can be, and nothing answered depending on what
//! was let go.
//!
//! The store here is over its bound from the start: every pool that comes
//! is listed asleep until a reader reaches it, and every sweep forgets the
//! least fresh. A made-up venue walks arrays past the three nearest its
//! price ([`FarWalk`]), so that a pool has far arrays to lose first.

#![forbid(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use dad_budget::{Bound, Ledger, Limit, PartId, PartSpec, Tier, GIB};
use dad_cold::memory::MemoryDirectory;
use dad_cold::Directory;
use dad_index::{
    Asks, Census, Index, IndexFollower, IndexPin, IndexSettings, Look, ASLEEP_BYTES, FORGOT_BYTES,
    FORGOT_LEAST, FORGOT_SHARE, LIVE_BYTES, PAIR_BYTES, POOL_PLACE_BITS,
};
use dad_ingest::{
    AccountWrite, Evicted, Follower, SlotSeen, SlotStatus, Store, WriteOrder, Writer,
};
use dad_search::guard::Limits;
use dad_search::market::{
    Edges, Looked, Market, MintId, MintInfo, Pinned, Pins, PoolId, Reading, Status, HELD, RANKED,
    TOP,
};
use dad_search::route::{self, judge, Ask, Buildable, Route, Scratch, Shape, VenueSet};
use dad_store::{Class, Origin, UnitId};
use dad_testkit::accounts::{address, token_account, Chain, Mint};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::walk::{array_of, Bin, WalkSpec};
use dad_testkit::{KIT_VAULTS, KIT_WALK};
use dad_token::address::CLOCK_SYSVAR;
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Decline, Held, Info, Leg, LegReq, Mode, Named,
    Pair, Pool, Query, Quoted, Refusal, Registry, Role, Row, Venue, Walk,
};

/// The arrays a pool of [`FarWalk`] reads past those of the kit's walk:
/// arrays 5 to 7, three past the active one at the most.
const FAR: std::ops::RangeInclusive<u32> = 5..=7;
/// A quote of more than this walks into the far arrays.
const BIG: u64 = 1 << 20;

/// **The kit's walking venue, with arrays past its near ones**: each pool
/// reads, at its widest walk, the kit's arrays and arrays 5 to 7 too, and a
/// quote of more than [`BIG`] reads those, refused with the first not held.
struct FarWalk;

static FAR_WALK: FarWalk = FarWalk;

struct FarPool {
    inner: Arc<dyn Pool>,
}

thread_local! {
    /// What a test runs at each quote of a [`FarPool`] on its thread,
    /// before the pool prices: from inside whoever asked for the quote.
    static AT_QUOTE: RefCell<Option<Rc<dyn Fn()>>> = const { RefCell::new(None) };
}

impl FarPool {
    fn far(&self) -> impl Iterator<Item = Address> + '_ {
        FAR.filter_map(|i| array_of(&self.inner.key(), i))
    }

    fn of(inner: Arc<dyn Pool>) -> Arc<dyn Pool> {
        Arc::new(FarPool { inner })
    }
}

impl Pool for FarPool {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }
    fn key(&self) -> Address {
        self.inner.key()
    }
    fn pair(&self) -> Pair {
        self.inner.pair()
    }
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = self.inner.reads(input, walk, accounts);
        if walk.0 > 3 {
            keys.extend(self.far());
        }
        keys
    }
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let watching = AT_QUOTE.with(|at| at.borrow().clone());
        if let Some(watching) = watching {
            watching();
        }
        if q.amount > BIG {
            for key in self.far() {
                if matches!(q.accounts.get(&key), Held::NotHeld) {
                    return Err(Refusal::NotHeld(key));
                }
            }
        }
        self.inner.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.inner.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        self.inner.reopen(accounts).map(|p| p.map(FarPool::of))
    }
}

impl Venue for FarWalk {
    fn info(&self) -> &'static Info {
        KIT_WALK.info()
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
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_WALK.open(at, accounts).map(FarPool::of)
    }
    fn row(&self) -> Row {
        KIT_WALK.row()
    }
}

/// **The kit's vaults, those a pool says are shared held by value**: read
/// at each quote, and named by nothing (a feed of a price, a program's own
/// account of its fees).
struct Unnamed;

struct UnnamedPool(Arc<dyn Pool>);

impl Pool for UnnamedPool {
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
        self.0.quote(q)
    }
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.0.at_spot(q)
    }
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.0.leg(req, accounts, clock)
    }
}

impl Venue for Unnamed {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let pool = KIT_VAULTS.open(at, accounts)?;
        Ok(Arc::new(UnnamedPool(pool)))
    }
    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

fn registry() -> Arc<Registry> {
    Arc::new(Registry::new([&FAR_WALK as &'static dyn Venue, &KIT_VAULTS]).unwrap())
}

fn mint(n: usize) -> Address {
    address(&format!("forget mint {n:04}"))
}

/// A store whose state tier holds `state` bytes, the index on its
/// ledger, a directory in memory whose notes hold `notes` bytes, and the
/// ledger.
fn parts(state: u64, notes: u64) -> (Arc<Store>, Arc<Index>, Arc<MemoryDirectory>, Arc<Ledger>) {
    parts_of(state, notes, 4, &IndexSettings::default())
}

/// [`parts`], the store of `shards` shards, the index set with `settings`.
fn parts_of(
    state: u64,
    notes: u64,
    shards: u32,
    settings: &IndexSettings,
) -> (Arc<Store>, Arc<Index>, Arc<MemoryDirectory>, Arc<Ledger>) {
    parts_in(registry(), state, notes, shards, settings)
}

/// [`parts_of`], the venues those of `registry`.
fn parts_in(
    registry: Arc<Registry>,
    state: u64,
    notes: u64,
    shards: u32,
    settings: &IndexSettings,
) -> (Arc<Store>, Arc<Index>, Arc<MemoryDirectory>, Arc<Ledger>) {
    let limit = Limit::from_bytes(GIB).unwrap();
    let mut specs = dad_store::PARTS.to_vec();
    specs.extend(dad_index::PARTS);
    // What the fixed parts and the memos take of the budget is not the
    // state tier's.
    let fixed: u64 = specs
        .iter()
        .filter_map(|s| match s.bound {
            Bound::Bytes(b) => Some(b),
            Bound::Share { bps, max } => {
                let share = limit.budget() * u64::from(bps) / 10_000;
                Some(max.map_or(share, |max| share.min(max)))
            }
            _ => None,
        })
        .sum();
    specs.push(PartSpec {
        name: "test.filler",
        tier: Tier::Fixed,
        bound: Bound::Bytes(limit.budget() - fixed - state),
    });
    let ledger = Arc::new(Ledger::new(Some(limit), &specs).unwrap().0);
    let part = PartSpec {
        name: "test.notes",
        tier: Tier::Fixed,
        bound: Bound::Bytes(notes),
    };
    let (notes, ids): (Ledger, Vec<PartId>) = Ledger::new(None, &[part]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], shards));
    let index = Index::new(
        registry,
        store.clone(),
        ledger.clone(),
        dir.clone(),
        settings,
    );
    (store, index, dir, ledger)
}

/// The entries and bytes of the part `name` of `ledger`.
fn part(ledger: &Ledger, name: &str) -> (u64, u64) {
    let report = ledger.report();
    let p = report.part(name).unwrap();
    (p.entries, p.bytes)
}

fn write(key: Address, account: &Account, slot: u64) -> AccountWrite {
    AccountWrite {
        key,
        owner: account.owner,
        lamports: account.lamports,
        data: account.data.clone(),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    }
}

/// Writes every account `chain` holds of `keys` at `slot`, then a
/// boundary, as the loop does; nothing is forgotten but by a sweep.
fn feed(w: &mut Writer<'_>, f: &mut IndexFollower, chain: &Chain, keys: &[Address], slot: u64) {
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    for key in keys {
        if let Held::Present(account) = Accounts::get(chain, key) {
            let write = write(*key, &account, slot);
            let role = f.role(&write);
            let put = w.put(write.clone(), role, Origin::Feed);
            f.written(w, &put, &write);
        }
    }
    f.boundary(w);
}

/// One step of a sweep, as the loop takes it: what went.
fn sweep(w: &mut Writer<'_>, f: &mut IndexFollower, rows: u32) -> Vec<Evicted> {
    let store = w.store();
    let mut gone = Vec::new();
    w.sweep(rows, &mut |v| {
        gone.push(v);
        f.forget(store, v)
    });
    gone
}

/// A walking pool of `base` and `quote` with bins in its far arrays too,
/// put on `chain`; its accounts.
fn far_pool(chain: &mut Chain, key: Address, base: Address, quote: Address) -> Vec<Address> {
    let mut spec = WalkSpec::new(key, base, quote);
    for i in 40..64 {
        spec = spec.bin(
            i,
            Bin {
                base: WalkSpec::DEPTH,
                quote: 0,
            },
        );
    }
    spec.put(chain);
    let s = spec.state;
    let mut keys = vec![key, s.base, s.quote, s.base_vault, s.quote_vault];
    keys.extend((0..8).filter_map(|i| array_of(&key, i)));
    keys
}

/// The number of the pool at `key`, where the index holds it.
fn number(index: &Index, key: &Address) -> Option<PoolId> {
    index.census().pool(key)?;
    (0..1u32 << (32 - POOL_PLACE_BITS))
        .flat_map(|life| (0..4_096).map(move |at| PoolId(at | (life << POOL_PLACE_BITS))))
        .find(|p| index.pool(*p).is_some_and(|pin| pin.held().key == *key))
}

/// The place a pool's number names: the store's unit of the pool.
fn place(at: PoolId) -> u32 {
    at.0 & ((1 << POOL_PLACE_BITS) - 1)
}

/// What the index says of the pool at `key`, read as a census reads it:
/// no reader's ask.
fn status(census: &Census, key: &Address) -> Option<Status> {
    census.pool(key).map(|p| p.status.clone())
}

/// A quote of `amount` of `input` on the pool `at`, as a reader makes it.
fn quote(index: &Index, at: PoolId, input: Address, amount: u64) -> Result<Quoted, Refusal> {
    let pin = index.pool(at).ok_or(Refusal::Degenerate("not held"))?;
    let held = pin.held();
    held.pool.quote(&Query {
        accounts: held.accounts,
        clock: &dad_testkit::CLOCK,
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
}

/// **Far arrays, then states, then pools; a pool leaves with its note.**
/// A store over its bound lists a new pool asleep; a reader reaching it
/// opens it on its own thread and the writer publishes it at the next
/// boundary. Then, the head moved on, one sweep step at a time: its far
/// arrays go first, and it is published narrowed (a small quote priced, a
/// large one refused with the far array's address, `not_held`); then its
/// state, and it is asleep, a reader's quote answered as before; then the
/// pool, whole: its note written to the directory again as fresh as the
/// head (the directory, which holds one note, had let its first go for the
/// newer pools'), its coins listed no more, and nothing of it held (red:
/// the note not written again; states not told to the store; a far array
/// not held taken as missing).
#[test]
fn far_arrays_then_states_then_pools_and_a_pool_leaves_with_its_note() {
    let (store, index, dir, _) = parts(1, 512);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (coin, other) = (mint(1), mint(2));
    let key = address("forget the far pool");
    let keys = far_pool(&mut chain, key, coin, other);
    feed(&mut w, &mut f, &chain, &keys, 100);
    assert!(!store.room());
    // Listed asleep: what a reader opens is all there.
    assert_eq!(status(&index.census(), &key), Some(Status::Trades));
    let at = number(&index, &key).unwrap();
    let ic = index.mint(&coin).unwrap();
    assert!(index.is_listed(ic));
    // Asked by that reader: published at the next boundary.
    feed(&mut w, &mut f, &chain, &[], 101);
    let published = index.pool(at).unwrap();
    assert_eq!(*published.held().status, Status::Trades);
    assert!(quote(&index, at, other, BIG * 2).is_ok());
    // Newer pools, each opened by a reader: their notes push the first
    // note of the far pool out of the directory.
    let mut newer = Vec::new();
    for n in 0..4 {
        let spec = VaultsSpec::new(
            address(&format!("forget a newer pool {n}")),
            mint(10 + n),
            mint(20 + n),
            [1_000_000, 1_000_000],
        );
        spec.put(&mut chain);
        let s = spec.state;
        feed(
            &mut w,
            &mut f,
            &chain,
            &[spec.key, s.base, s.quote, s.base_vault, s.quote_vault],
            200,
        );
        let n = number(&index, &spec.key).unwrap();
        index.pool(n).unwrap();
        feed(&mut w, &mut f, &chain, &[], 201);
        newer.push(spec.key);
    }
    let mut notes = Vec::new();
    dir.pools_of(&coin, None, &mut notes).unwrap();
    assert!(notes.is_empty(), "the first note let go");
    // The head moves on: the far pool is the oldest.
    feed(&mut w, &mut f, &chain, &[], 100 + 64 * 20);
    let mine = |gone: &[Evicted]| -> Vec<Class> {
        gone.iter()
            .filter(|v| v.unit == UnitId(at.0))
            .map(|v| v.class)
            .collect()
    };
    let mut classes = Vec::new();
    let mut seen = Vec::new();
    while !classes.contains(&Class::Own) {
        let gone = sweep(&mut w, &mut f, 1);
        assert!(!gone.is_empty(), "the sweep went dry: {classes:?}");
        classes.extend(mine(&gone));
        f.boundary(&mut w);
        let census = index.census();
        seen.push((classes.clone(), status(&census, &key)));
        if classes == [Class::Far] {
            let far = gone[0].key;
            assert!(FAR.filter_map(|i| array_of(&key, i)).any(|k| k == far));
            assert_eq!(status(&census, &key), Some(Status::Narrowed));
            assert!(
                quote(&index, at, other, 1_000).is_ok(),
                "priced on what it holds"
            );
            assert_eq!(
                quote(&index, at, other, BIG * 2),
                Err(Refusal::NotHeld(far)),
                "past it, not held, named"
            );
            // A state of the moment held whole meanwhile.
            assert!(published
                .held()
                .pool
                .quote(&Query {
                    accounts: published.held().accounts,
                    clock: &dad_testkit::CLOCK,
                    input: other,
                    amount: BIG * 2,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                })
                .is_ok());
        }
        if classes.last() == Some(&Class::State) {
            assert_eq!(status(&census, &key), Some(Status::Narrowed), "asleep");
        }
    }
    assert_eq!(
        classes,
        [Class::Far, Class::Far, Class::Far, Class::State, Class::Own],
        "{seen:?}"
    );
    assert_eq!(status(&index.census(), &key), None, "gone whole");
    assert!(index.pool(at).is_none_or(|pin| pin.held().key != key));
    dir.pools_of(&coin, None, &mut notes).unwrap();
    assert_eq!(
        notes
            .iter()
            .map(|n| (n.pool, n.seen_slot))
            .collect::<Vec<_>>(),
        [(key, 100 + 64 * 20)],
        "its note, as fresh as the head"
    );
    assert!(notes[0].reads.contains(&array_of(&key, 6).unwrap()));
    assert!(!index.is_listed(ic), "its coin listed no more");
    assert_eq!(
        index.looked(&coin),
        Looked::Unknown,
        "nor looked at in full"
    );
    // Nothing of it held: its accounts in the store went with it.
    for k in &keys[3..] {
        assert!(matches!(store.get(k), dad_store::Got::NotHeld), "{k}");
    }
}

/// **A pool forgotten is found through the directory after ten
/// times as many pools pass.** A pool no venue derives leaves memory: its
/// coins are listed no more, nor looked at in full, and stay so while ten
/// times as many pools come, are opened and leave; the directory still
/// notes it, so that a request for its coin reads it there, and once the
/// accounts its note names are read again its coin is listed. A pool a
/// request derived from its coin leaves no note, being found by deriving;
/// its coin is not listed either until it is in memory again (red: the
/// coin's mark not cleared).
#[test]
fn a_pool_forgotten_is_found_through_the_directory_after_ten_times_as_many_pass() {
    let (store, index, dir, _) = parts(1, 1 << 30);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (coin, wrapped) = (mint(1), dad_token::address::WRAPPED_SOL_MINT);
    let lone = address("forget the lone pool");
    let derived = KIT_VAULTS.derive(&mint(2))[0].pool;
    let mut keys = far_pool(&mut chain, lone, coin, mint(3));
    let canonical = VaultsSpec::new(derived, mint(2), wrapped, [1_000_000, 1_000_000]);
    canonical.put(&mut chain);
    let s = canonical.state;
    keys.extend([derived, s.base, s.quote, s.base_vault, s.quote_vault]);
    feed(&mut w, &mut f, &chain, &keys, 100);
    let (ic, i2) = (index.mint(&coin).unwrap(), index.mint(&mint(2)).unwrap());
    assert!(index.is_listed(ic) && index.is_listed(i2));
    // Both opened by a reader, and noted when first published; a request
    // derives the second's coin.
    for key in [lone, derived] {
        index.pool(number(&index, &key).unwrap()).unwrap();
    }
    let mut look = Look::new();
    index.look(&[mint(2)], &mut look);
    if let Some(work) = look.work(&index) {
        work(&mut w, &mut f);
    }
    feed(&mut w, &mut f, &chain, &[], 101);
    let mut seen = 0;
    let mut slot = 200;
    let gone_both = |index: &Index| {
        let census = index.census();
        census.pool(&lone).is_none() && census.pool(&derived).is_none()
    };
    while !gone_both(&index) {
        sweep(&mut w, &mut f, 4_096);
        feed(&mut w, &mut f, &chain, &[], slot);
        slot += 64;
        seen += 1;
        assert!(seen < 100, "never forgotten");
    }
    assert!(!index.is_listed(ic), "the lone pool's coin");
    assert!(!index.is_listed(i2), "the derived pool's coin");
    // Ten times as many pools come and go.
    for n in 0..20 {
        let spec = VaultsSpec::new(
            address(&format!("forget passing pool {n}")),
            mint(100 + n),
            mint(200 + n),
            [1_000, 1_000],
        );
        spec.put(&mut chain);
        let s = spec.state;
        feed(
            &mut w,
            &mut f,
            &chain,
            &[spec.key, s.base, s.quote, s.base_vault, s.quote_vault],
            slot,
        );
        if let Some(at) = number(&index, &spec.key) {
            index.pool(at);
        }
        slot += 64;
        feed(&mut w, &mut f, &chain, &[], slot);
        sweep(&mut w, &mut f, 4_096);
    }
    assert!(!index.is_listed(ic), "still not listed");
    assert_eq!(index.looked(&coin), Looked::Unknown);
    let mut notes = Vec::new();
    dir.pools_of(&coin, None, &mut notes).unwrap();
    assert_eq!(notes.iter().map(|n| n.pool).collect::<Vec<_>>(), [lone]);
    dir.pools_of(&mint(2), None, &mut notes).unwrap();
    assert_eq!(notes.len(), 1, "noted when first held, never again");
    assert!(notes[0].seen_slot <= 101);
    // The accounts its note names read again, as a read of the
    // directory would: in memory again, its coin listed once more.
    dir.pools_of(&coin, None, &mut notes).unwrap();
    let mut again = vec![notes[0].pool];
    again.extend(notes[0].reads.iter().copied());
    again.extend([coin, mint(3)]);
    feed(&mut w, &mut f, &chain, &again, slot + 64);
    assert!(index.census().pool(&lone).is_some(), "in memory again");
    assert!(index.is_listed(ic));
    assert!(!index.is_listed(i2), "the derived pool is not read yet");
}

/// **A pool leaves with its note unless a coin derived it**, as its entry
/// knows: with no derivation at its leaving. Three pools of vaults, each
/// opened by a reader, then swept out one row at a time: one no venue
/// derives, the canonical pool of a coin a request derived, and the
/// canonical pool of a coin no request derived. The first and the third
/// leave with their notes written again, as fresh as the head; the second
/// is found again by deriving, and its note is the one written when it was
/// first published.
///
/// Red: the leaving decided by the venue's derivation (the third not
/// noted again); every pool noted (the second noted again); none noted.
#[test]
fn a_pool_leaves_with_its_note_unless_a_coin_derived_it() {
    let (store, index, dir, _) = parts(1, 1 << 30);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let wrapped = dad_token::address::WRAPPED_SOL_MINT;
    let lone = address("forget a pool no venue derives");
    let derived = KIT_VAULTS.derive(&mint(2))[0].pool;
    let unasked = KIT_VAULTS.derive(&mint(4))[0].pool;
    let mut keys = Vec::new();
    for (key, base, quote) in [
        (lone, mint(1), mint(3)),
        (derived, mint(2), wrapped),
        (unasked, mint(4), wrapped),
    ] {
        let spec = VaultsSpec::new(key, base, quote, [1_000_000, 1_000_000]);
        spec.put(&mut chain);
        let s = spec.state;
        keys.extend([key, s.base, s.quote, s.base_vault, s.quote_vault]);
    }
    feed(&mut w, &mut f, &chain, &keys, 100);
    for key in [lone, derived, unasked] {
        index.pool(number(&index, &key).unwrap()).unwrap();
    }
    // A request derives the second's coin; none the third's.
    let mut look = Look::new();
    index.look(&[mint(2)], &mut look);
    if let Some(work) = look.work(&index) {
        work(&mut w, &mut f);
    }
    feed(&mut w, &mut f, &chain, &[], 101);
    let head = 100 + 64 * 20;
    feed(&mut w, &mut f, &chain, &[], head);
    let gone = |index: &Index| {
        let census = index.census();
        [lone, derived, unasked]
            .iter()
            .all(|key| census.pool(key).is_none())
    };
    let mut steps = 0;
    while !gone(&index) {
        assert!(!sweep(&mut w, &mut f, 1).is_empty(), "the sweep went dry");
        f.boundary(&mut w);
        steps += 1;
        assert!(steps < 200, "never all gone");
    }
    let mut notes = Vec::new();
    let mut seen = |mint: Address| -> Vec<(Address, u64)> {
        dir.pools_of(&mint, None, &mut notes).unwrap();
        notes.iter().map(|n| (n.pool, n.seen_slot)).collect()
    };
    assert_eq!(seen(mint(1)), [(lone, head)], "no venue derives it");
    assert_eq!(seen(mint(4)), [(unasked, head)], "no request derived it");
    let first = seen(mint(2));
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].0, derived);
    assert!(first[0].1 <= 101, "a coin derived it: {first:?}");
}

/// **Room, and nothing kept of a pool that left.** Over its bound, a
/// pool that comes is listed asleep, not opened; a reader reaching it gets
/// its state, opened on the reader's thread, and the writer publishes it
/// at the next boundary. The pool left whole, its number is given to the
/// next pool that comes, and the index holds no more places than before
/// (red: no room asked before opening; a number never given again).
#[test]
fn a_pool_with_no_room_is_asleep_until_asked_and_its_place_is_given_again() {
    let (store, index, _, ledger) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let spec = VaultsSpec::new(address("forget pool a"), mint(1), mint(2), [10_000, 10_000]);
    spec.put(&mut chain);
    let s = spec.state;
    feed(
        &mut w,
        &mut f,
        &chain,
        &[spec.key, s.base, s.quote, s.base_vault, s.quote_vault],
        100,
    );
    let census = index.census();
    assert_eq!(status(&census, &spec.key), Some(Status::Trades));
    assert_eq!(
        (
            part(&ledger, "index.pools").0,
            part(&ledger, "index.states")
        ),
        (1, (0, 0)),
        "listed, counted as a pool; no state: asleep"
    );
    let ia = index.mint(&mint(1)).unwrap();
    let mut edges = Edges::new();
    assert_eq!(index.edges(ia, &mut edges), 1);
    // Its number, read of the list: no state of it is.
    let at = edges[0].pool;
    assert_eq!(index.depth(at, ia), 10_000, "as it was kept asleep");
    // Held, as whoever is about to price it does: it opens nothing and asks
    // nothing. Nor does a number no pool has.
    let mut pins = [const { None }; HELD];
    index.hold(&[at, PoolId(u32::MAX), PoolId(0)], ia, 1_000, &mut pins);
    assert!(pins.iter().all(Option::is_none));
    feed(&mut w, &mut f, &chain, &[], 100);
    assert_eq!(part(&ledger, "index.states").0, 0, "held: still asleep");
    assert!(quote(&index, at, mint(1), 1_000).is_ok());
    assert_eq!(
        part(&ledger, "index.states").0,
        0,
        "opened by the reader alone"
    );
    feed(&mut w, &mut f, &chain, &[], 101);
    assert_eq!(part(&ledger, "index.states").0, 1, "asked: published");
    assert_eq!(index.depth(at, ia), 10_000, "as its state says");
    assert_eq!(index.edges(ia, &mut Default::default()), 1);
    // Forgotten whole, then another pool comes.
    let mut gone = Vec::new();
    while !gone
        .iter()
        .any(|v: &Evicted| v.unit == UnitId(place(at)) && v.class == Class::Own)
    {
        feed(&mut w, &mut f, &chain, &[], 200 + 64 * gone.len() as u64);
        gone.extend(sweep(&mut w, &mut f, 4_096));
    }
    feed(&mut w, &mut f, &chain, &[], 10_000);
    assert_eq!(index.edges(ia, &mut Default::default()), 0);
    assert_eq!(index.depth(at, ia), 0, "left");
    let next = VaultsSpec::new(address("forget pool b"), mint(3), mint(4), [10_000, 10_000]);
    next.put(&mut chain);
    let n = next.state;
    feed(
        &mut w,
        &mut f,
        &chain,
        &[next.key, n.base, n.quote, n.base_vault, n.quote_vault],
        10_001,
    );
    let given = number(&index, &next.key).unwrap();
    assert_eq!(place(given), place(at), "its place, given again");
    assert_ne!(given, at, "under a number of its own");
    assert!(index.pool(at).is_none(), "the number held answers no pool");
    let third = index.mint(&mint(3)).unwrap();
    assert_eq!((index.depth(at, ia), index.depth(at, third)), (0, 0));
    assert_eq!(index.depth(given, third), 10_000);
    assert_eq!(index.census().pool(&spec.key), None);
}

/// The pool's keys, as the feed writes them.
fn keys_of(spec: &VaultsSpec) -> Vec<Address> {
    let s = spec.state;
    vec![spec.key, s.base, s.quote, s.base_vault, s.quote_vault]
}

/// Sweeps, the head moving on 64 slots a step from `slot`, until the
/// store forgot the pool at `place` whole: the slot it is at then.
fn forget_whole(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    chain: &Chain,
    keep: &[Address],
    place: u32,
    mut slot: u64,
) -> u64 {
    loop {
        feed(w, f, chain, keep, slot);
        slot += 64;
        let gone = sweep(w, f, 4_096);
        if gone
            .iter()
            .any(|v| v.unit == UnitId(place) && v.class == Class::Own)
        {
            return slot;
        }
        assert!(slot < 100_000, "never forgotten");
    }
}

/// **A number a reader holds names one pool, or none, never another**,
/// for as long as its ask runs. A reader copies
/// the edge of a pool of a hub; the store forgets the pool whole; a pool
/// of the hub and another coin comes before the boundary that publishes
/// the hub's list without it, and a third after it. The second does not
/// take the place the first left, the third does, under a number of its
/// own: the number the reader held answers no pool, nor is it either new
/// pool's (red: the place given again before that boundary, the second
/// pool answering under the number held; the life not read where a
/// number is pinned, the third answering under it).
#[test]
fn a_number_a_reader_holds_never_answers_another_pool() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let hub = mint(1);
    let specs: Vec<VaultsSpec> = (0..3)
        .map(|n| {
            let spec = VaultsSpec::new(
                address(&format!("forget held pool {n}")),
                hub,
                mint(2 + n),
                [10_000_000, 10_000_000 * (n as u64 + 1)],
            );
            spec.put(&mut chain);
            spec
        })
        .collect();
    feed(&mut w, &mut f, &chain, &keys_of(&specs[0]), 100);
    let (ih, i2) = (index.mint(&hub).unwrap(), index.mint(&mint(2)).unwrap());
    let mut edges = Edges::new();
    assert_eq!(index.pair(ih, i2, &mut edges), 1);
    let held = edges[0].pool;
    assert_eq!(index.pool(held).map(|p| p.held().key), Some(specs[0].key));
    let slot = forget_whole(&mut w, &mut f, &chain, &[], place(held), 200);
    // Before the boundary: the second pool's accounts written, then the
    // boundary that lists the hub without the first.
    feed(&mut w, &mut f, &chain, &keys_of(&specs[1]), slot);
    feed(&mut w, &mut f, &chain, &keys_of(&specs[2]), slot + 1);
    feed(&mut w, &mut f, &chain, &[], slot + 2);
    let second = number(&index, &specs[1].key).unwrap();
    let third = number(&index, &specs[2].key).unwrap();
    assert_ne!(place(second), place(held), "not before the boundary");
    assert_eq!(place(third), place(held), "the place, given again after it");
    assert!(second != held && third != held);
    assert!(
        index.pool(held).is_none(),
        "the number held answers {:?}",
        index.pool(held).map(|p| p.held().key)
    );
    assert_eq!(index.depth(held, ih), 0);
}

/// The `Clock` sysvar at `slot`.
fn clock_at(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    dad_testkit::accounts::account(
        Address::from_str_const("Sysvar1111111111111111111111111111111111111"),
        bytes,
        1,
    )
}

/// As [`feed`], the `Clock` written at `slot` too: what a search reads.
fn timed(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    chain: &mut Chain,
    keys: &[Address],
    slot: u64,
) {
    chain.put(CLOCK_SYSVAR, clock_at(slot));
    let mut all = keys.to_vec();
    all.push(CLOCK_SYSVAR);
    feed(w, f, chain, &all, slot);
}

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

/// **The index, and what the writer does at an ask's pin**: its first,
/// or the one after `after` of them. An ask made through it is the
/// index's: it begins and ends there.
struct Racing<'a> {
    index: &'a Index,
    hook: RefCell<Option<Box<dyn FnOnce() + 'a>>>,
    after: Cell<u32>,
    /// The hook runs once the first states are held, and not at a pin.
    on_hold: bool,
}

impl Racing<'_> {
    /// A pin, or the states of a list held: the hook runs before the first,
    /// or the one after `after` of them.
    fn at_a_pin(&self) {
        match self.after.get() {
            0 => self.run(),
            left => self.after.set(left - 1),
        }
    }

    fn run(&self) {
        let hook = self.hook.borrow_mut().take();
        if let Some(hook) = hook {
            hook();
        }
    }
}

impl Market for Racing<'_> {
    type Pin<'m>
        = IndexPin
    where
        Self: 'm;
    fn mint(&self, key: &Address) -> Option<MintId> {
        self.index.mint(key)
    }
    fn mint_info(&self, mint: MintId) -> MintInfo {
        self.index.mint_info(mint)
    }
    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        self.index.edges(mint, out)
    }
    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        self.index.pair(a, b, out)
    }
    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        self.index.top(a, b, input, band, out)
    }
    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.index.near(mint, out)
    }
    fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
        self.index.depth(pool, mint)
    }
    fn degree(&self, mint: MintId) -> usize {
        self.index.degree(mint)
    }
    fn hubs(&self) -> &[MintId] {
        self.index.hubs()
    }
    fn hold(&self, pools: &[PoolId], from: MintId, amount: u64, pins: &mut Pins<IndexPin>) {
        if !self.on_hold {
            self.at_a_pin();
        }
        self.index.hold(pools, from, amount, pins);
        if self.on_hold {
            self.run();
        }
    }
    fn pool(&self, at: PoolId) -> Option<IndexPin> {
        if !self.on_hold {
            self.at_a_pin();
        }
        self.index.pool(at)
    }
    fn looked(&self, mint: &Address) -> Looked {
        self.index.looked(mint)
    }
    fn stopped(&self, a: MintId, b: MintId) -> Option<IndexPin> {
        self.index.stopped(a, b)
    }
    fn migrating(&self, mint: MintId) -> bool {
        self.index.migrating(mint)
    }
    fn epoch(&self, mint: MintId) -> u32 {
        self.index.epoch(mint)
    }
    fn clock(&self) -> Option<Clock> {
        self.index.clock()
    }
    fn head(&self) -> u64 {
        self.index.head()
    }
    fn used(&self, pool: PoolId) {
        self.index.used(pool)
    }
    fn read_begin(&self) -> u64 {
        self.index.read_begin()
    }
    fn read_done(&self, begun: u64) {
        self.index.read_done(begun);
    }
}

/// **A search racing a place given again serves no other pool.** A search
/// of one step from a hub to a coin copies the pair's edges; at its first
/// pin the writer forgets the pair's one pool whole and gives its place to
/// a pool of the hub and another coin, published. The search answers no
/// route of the other pair (red: the hub to the other coin through the
/// other pool, served as the pair's route).
#[test]
fn a_search_racing_a_place_given_again_serves_no_route_of_another_pair() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (hub, two, three) = (mint(1), mint(2), mint(3));
    let pool = |name: &str, base, quote, held| VaultsSpec::new(address(name), base, quote, held);
    let a = pool("forget race a", hub, two, [10_000_000_000, 10_000_000_000]);
    let b = pool(
        "forget race b",
        hub,
        three,
        [10_000_000_000, 30_000_000_000],
    );
    // A pool of coin two kept fresh, so that its mint stays held.
    let c = pool(
        "forget race c",
        two,
        mint(4),
        [10_000_000_000, 10_000_000_000],
    );
    for spec in [&a, &b, &c] {
        spec.put(&mut chain);
    }
    timed(&mut w, &mut f, &mut chain, &keys_of(&a), 100);
    timed(&mut w, &mut f, &mut chain, &keys_of(&c), 100);
    let ih = index.mint(&hub).unwrap();
    let mut edges = Edges::new();
    index.edges(ih, &mut edges);
    let at = edges[0].pool;
    index.pool(at).unwrap();
    timed(&mut w, &mut f, &mut chain, &[], 101);
    let ask = Ask {
        input: hub,
        output: two,
        amount: 1_000_000,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 1,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    let mut scratch = Scratch::new();
    let calm = route::quote(&*index, &Builds, &ask, None, &mut scratch).unwrap();
    assert_eq!(calm.routes[0].steps[0].pool, a.key);
    let hook = {
        let mut chain = chain.clone();
        let (w, f) = (&mut w, &mut f);
        let (b_keys, c_keys) = (keys_of(&b), keys_of(&c));
        move || {
            let mut slot = 200;
            loop {
                timed(w, f, &mut chain, &c_keys, slot);
                slot += 64;
                let gone = sweep(w, f, 4_096);
                if gone
                    .iter()
                    .any(|v| v.unit == UnitId(place(at)) && v.class == Class::Own)
                {
                    break;
                }
                assert!(slot < 100_000, "never forgotten");
            }
            timed(w, f, &mut chain, &c_keys, slot + 1);
            timed(w, f, &mut chain, &b_keys, slot + 2);
            timed(w, f, &mut chain, &[], slot + 3);
        }
    };
    let racing = Racing {
        index: &index,
        hook: RefCell::new(Some(Box::new(hook))),
        after: Cell::new(0),
        on_hold: false,
    };
    let raced = route::quote(&racing, &Builds, &ask, None, &mut scratch);
    let b_at = number(&index, &b.key).unwrap();
    assert_eq!(place(b_at), place(at), "the place, given to the other pool");
    if let Ok(answer) = &raced {
        for step in answer.routes.iter().flat_map(|r| r.steps.iter()) {
            assert!(
                step.pool != b.key && step.output != three,
                "served {} -> {} through {}",
                step.input,
                step.output,
                step.pool
            );
        }
    }
}

/// As [`forget_whole`], the `Clock` written and `keep` kept fresh at
/// every step, then the boundary that gives the place up: the slot after.
fn left_whole(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    chain: &mut Chain,
    keep: &[Address],
    place: u32,
    mut slot: u64,
) -> u64 {
    loop {
        timed(w, f, chain, keep, slot);
        slot += 64;
        let gone = sweep(w, f, 4_096);
        if gone
            .iter()
            .any(|v| v.unit == UnitId(place) && v.class == Class::Own)
        {
            timed(w, f, chain, keep, slot);
            return slot + 1;
        }
        assert!(slot < 1_000_000, "never forgotten");
    }
}

/// **What the writer does under an ask that holds the number `at`**, a
/// pool's first: the pool is forgotten whole; fifteen pools of the hub
/// (mint 1) and a coin of their own come to its place and go, which
/// spends it; then
/// the pool `other` comes and is published, and one boundary more. `keep`
/// is kept fresh throughout. The number `other` has, and what the index
/// says of its asks then.
fn spend_under(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    chain: &mut Chain,
    index: &Index,
    keep: &[Address],
    other: &VaultsSpec,
    at: PoolId,
) -> (PoolId, Asks) {
    let mut slot = left_whole(w, f, chain, keep, place(at), 200);
    for n in 0..15 {
        let passing = VaultsSpec::new(
            address(&format!("forget passing pool {n:02}")),
            mint(1),
            address(&format!("forget passing coin {n:02}")),
            [10_000_000_000, 10_000_000_000],
        );
        passing.put(chain);
        let mut keys = keys_of(&passing);
        keys.extend_from_slice(keep);
        timed(w, f, chain, &keys, slot);
        assert_eq!(
            number(index, &passing.key).map(place),
            Some(place(at)),
            "pool {n} takes the place left"
        );
        slot = left_whole(w, f, chain, keep, place(at), slot + 64);
    }
    let mut keys = keys_of(other);
    keys.extend_from_slice(keep);
    timed(w, f, chain, &keys, slot);
    timed(w, f, chain, keep, slot + 1);
    let other_at = number(index, &other.key).expect("the other pool is held");
    (other_at, index.asks())
}

/// The pools of the two races below on `chain`, the first and the one
/// that keeps coin two held fed and published: `a` of the hub and coin
/// two, `c` of coin two and coin four, and the number of `a`.
fn raced_pools(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    chain: &mut Chain,
    index: &Index,
    name: &str,
) -> (VaultsSpec, VaultsSpec, PoolId) {
    let held = [10_000_000_000, 10_000_000_000];
    let a = VaultsSpec::new(address(&format!("{name} a")), mint(1), mint(2), held);
    let c = VaultsSpec::new(address(&format!("{name} c")), mint(2), mint(4), held);
    a.put(chain);
    c.put(chain);
    timed(w, f, chain, &keys_of(&a), 100);
    timed(w, f, chain, &keys_of(&c), 100);
    let mut edges = Edges::new();
    index.edges(index.mint(&mint(1)).unwrap(), &mut edges);
    let at = edges[0].pool;
    assert_eq!(index.pool(at).map(|p| p.held().key), Some(a.key));
    timed(w, f, chain, &[], 101);
    (a, c, at)
}

/// One step from the hub to coin two.
fn hub_to_two() -> Ask {
    Ask {
        input: mint(1),
        output: mint(2),
        amount: 1_000_000,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 1,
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

/// **A search racing a place whose lives are spent serves no other
/// pool.** A search of one step from a hub to coin two copies the pair's
/// edge; at its first pin the writer forgets the pool whole, turns its
/// place over until its lives are spent, and brings a pool of the hub and
/// coin three. The search is an ask of the index: the place waits for it,
/// the other pool takes a number of its own, and the search serves
/// nothing of the other pair. Once it has answered, the next boundary
/// gives the place back and the next pool takes it at its first life
/// (red: the search saying no ask, the place given back under it, the
/// other pool under the number held, the ask for coin two served through
/// the pool of the hub and coin three).
#[test]
fn a_search_racing_a_spent_place_serves_no_route_of_another_pair() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (hub, three) = (mint(1), mint(3));
    let (a, c, at) = raced_pools(&mut w, &mut f, &mut chain, &index, "forget spent race");
    let b = VaultsSpec::new(
        address("forget spent race b"),
        hub,
        three,
        [10_000_000_000, 30_000_000_000],
    );
    b.put(&mut chain);
    let ask = hub_to_two();
    let mut scratch = Scratch::new();
    let calm = route::quote(&*index, &Builds, &ask, None, &mut scratch).unwrap();
    assert_eq!(calm.routes[0].steps[0].pool, a.key);
    let seen = RefCell::new(None);
    let raced = {
        let hook = {
            let (w, f, chain, index) = (&mut w, &mut f, &mut chain, &*index);
            let (seen, b, keep) = (&seen, &b, keys_of(&c));
            move || {
                *seen.borrow_mut() = Some(spend_under(w, f, chain, index, &keep, b, at));
            }
        };
        let racing = Racing {
            index: &index,
            hook: RefCell::new(Some(Box::new(hook))),
            after: Cell::new(0),
            on_hold: false,
        };
        route::quote(&racing, &Builds, &ask, None, &mut scratch)
    };
    let (b_at, asks) = seen.take().expect("the search pinned a pool");
    if let Ok(answer) = &raced {
        for step in answer.routes.iter().flat_map(|r| r.steps.iter()) {
            assert!(
                step.pool != b.key && step.output != three,
                "served {} -> {} through {} paying {}",
                step.input,
                step.output,
                step.pool,
                step.amount_out
            );
        }
    }
    assert_ne!(b_at, at, "the other pool under the number the search holds");
    assert_eq!(
        (asks.running, asks.waiting),
        (1, 1),
        "the search is an ask, and the spent place waits for it"
    );
    // The search answered: the place is given back at the next boundary.
    let slot = index.head() + 1;
    timed(&mut w, &mut f, &mut chain, &keys_of(&c), slot);
    assert_eq!(index.asks().waiting, 0);
    let next = VaultsSpec::new(
        address("forget spent race next"),
        hub,
        mint(5),
        [10_000_000_000, 10_000_000_000],
    );
    next.put(&mut chain);
    timed(&mut w, &mut f, &mut chain, &keys_of(&next), slot + 1);
    assert_eq!(
        number(&index, &next.key),
        Some(PoolId(place(at))),
        "the place, its first life again"
    );
}

/// **A pinned route judged while its pool's place is spent is priced on
/// no other pool.** A route of one step through a pool of a hub and coin
/// two is judged; after the judging checked the step's address, at its
/// second pin, the writer forgets the pool whole, spends its place, and
/// brings another pool of the same pair at another price. The judging is
/// an ask of the index: the place waits for it, the other pool takes a
/// number of its own, and the route is not judged, its pool gone (red:
/// the judging saying no ask, the place given back under it, the route
/// judged on the other pool's price).
#[test]
fn a_judging_racing_a_spent_place_prices_no_other_pool() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (hub, two) = (mint(1), mint(2));
    let (a, c, at) = raced_pools(&mut w, &mut f, &mut chain, &index, "forget judged race");
    let b = VaultsSpec::new(
        address("forget judged race b"),
        hub,
        two,
        [10_000_000_000, 30_000_000_000],
    );
    b.put(&mut chain);
    let mut scratch = Scratch::new();
    let calm = route::quote(&*index, &Builds, &hub_to_two(), None, &mut scratch).unwrap();
    let step = &calm.routes[0].steps[0];
    assert_eq!((step.pool, step.pool_id), (a.key, at));
    let calmly = judge(&*index, &calm.routes, Limits::DEFAULT, &mut scratch);
    assert!(calmly.is_ok(), "{calmly:?}");
    let seen = RefCell::new(None);
    let judged = {
        let hook = {
            let (w, f, chain, index) = (&mut w, &mut f, &mut chain, &*index);
            let (seen, b, keep) = (&seen, &b, keys_of(&c));
            move || {
                *seen.borrow_mut() = Some(spend_under(w, f, chain, index, &keep, b, at));
            }
        };
        let racing = Racing {
            index: &index,
            hook: RefCell::new(Some(Box::new(hook))),
            after: Cell::new(1),
            on_hold: false,
        };
        judge(&racing, &calm.routes, Limits::DEFAULT, &mut scratch)
    };
    let (b_at, asks) = seen.take().expect("the judging pinned the pool twice");
    assert!(
        judged.is_err(),
        "a route through {} judged on {}: {judged:?}",
        a.key,
        b.key
    );
    assert_ne!(b_at, at, "the other pool under the number the route holds");
    assert_eq!(
        (asks.running, asks.waiting),
        (1, 1),
        "the judging is an ask, and the spent place waits for it"
    );
}

/// **The ranker's pass is an ask**: while it prices the pools of a pair
/// of enough pools for ranks, the index counts one ask running, so that a
/// place spent meanwhile waits for the pass's end as for a search's; none
/// runs before or after (red: the pass saying no ask, none counted while
/// it prices). That the ask begins before the pass reads its first
/// number is held by reading alone: the pass's first line, before the
/// ranked pairs are loaded; the counts here are of its quotes.
#[test]
fn the_rankers_pass_is_an_ask_while_it_prices() {
    let (store, index, _, _) = parts(64 << 20, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (base, quote) = (mint(1), mint(2));
    let mut keys = Vec::new();
    for n in 0..RANKED {
        let key = address(&format!("forget ranked pool {n:02}"));
        keys.extend(far_pool(&mut chain, key, base, quote));
    }
    timed(&mut w, &mut f, &mut chain, &keys, 100);
    let (ia, ib) = (index.mint(&base).unwrap(), index.mint(&quote).unwrap());
    assert_eq!(index.pair(ia, ib, &mut Edges::new()), RANKED);
    let mut ranker = index.ranker().unwrap();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let watching: Rc<dyn Fn()> = {
        let (index, seen) = (index.clone(), seen.clone());
        Rc::new(move || seen.borrow_mut().push(index.asks().running))
    };
    assert_eq!(index.asks().running, 0);
    AT_QUOTE.with(|at| *at.borrow_mut() = Some(watching));
    let ranked = ranker.pass(Instant::now());
    AT_QUOTE.with(|at| *at.borrow_mut() = None);
    assert_eq!(ranked, 1, "the pair is ranked");
    let seen = seen.borrow();
    assert!(seen.len() >= RANKED, "{} quotes in the pass", seen.len());
    assert!(
        seen.iter().all(|running| *running == 1),
        "asks running at the pass's quotes: {:?}",
        &seen[..8]
    );
    assert_eq!(index.asks().running, 0);
}

/// **A pool a rank leaves out for an account not held has it asked**
/// (a concentrated-liquidity pool of a busy pair refused
/// `not_held` for a tick array at every rung, in no rank of a pair of more
/// than 24 pools, so no search met it and nothing read the array). A pair
/// of enough pools for ranks, one of them narrowed: fed with none of its
/// far arrays, it prices the small rungs and is refused `not_held` with
/// its first far array past [`BIG`]. A pass of the ranker asks for that
/// array to be read, once, from the index's head, so that a `null` there
/// or past it is its absence (red: nothing asked).
#[test]
fn a_pool_a_rank_leaves_out_for_an_account_not_held_has_it_asked() {
    let (store, index, _, _) = parts(64 << 20, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (base, quote) = (mint(1), mint(2));
    let narrowed = address("forget ranked pool 00");
    let mut keys = Vec::new();
    for n in 0..RANKED {
        let key = address(&format!("forget ranked pool {n:02}"));
        keys.extend(far_pool(&mut chain, key, base, quote));
    }
    let far: Vec<Address> = FAR.filter_map(|i| array_of(&narrowed, i)).collect();
    keys.retain(|k| !far.contains(k));
    timed(&mut w, &mut f, &mut chain, &keys, 100);
    let (ia, ib) = (index.mint(&base).unwrap(), index.mint(&quote).unwrap());
    assert_eq!(index.pair(ia, ib, &mut Edges::new()), RANKED);
    assert_eq!(status(&index.census(), &narrowed), Some(Status::Narrowed));
    assert!(!index.fetch_asked(&far[0]));
    let mut ranker = index.ranker().unwrap();
    assert_eq!(ranker.pass(Instant::now()), 1, "the pair is ranked");
    let mut asked = Vec::new();
    index.fetch_some(dad_index::ASKED, &mut asked);
    let of_far: Vec<_> = asked.iter().filter(|a| far.contains(&a.key)).collect();
    assert_eq!(of_far.len(), 1, "the first far array, once: {asked:?}");
    assert_eq!(
        (of_far[0].key, of_far[0].slot),
        (far[0], 100),
        "from the head"
    );
}

/// **A census is an ask while it reads the pools**: while it prices each
/// pool it holds, the index counts one ask running, so that a place
/// spent meanwhile waits for the census's end as for a search's; none
/// runs before or after (red: the census saying no ask, none counted
/// while it prices).
#[test]
fn a_census_is_an_ask_while_it_reads_the_pools() {
    let (store, index, _, _) = parts(64 << 20, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (base, quote) = (mint(1), mint(2));
    let mut keys = Vec::new();
    for n in 0..2 {
        let key = address(&format!("forget census pool {n}"));
        keys.extend(far_pool(&mut chain, key, base, quote));
    }
    timed(&mut w, &mut f, &mut chain, &keys, 100);
    let seen = Rc::new(RefCell::new(Vec::new()));
    let watching: Rc<dyn Fn()> = {
        let (index, seen) = (index.clone(), seen.clone());
        Rc::new(move || seen.borrow_mut().push(index.asks().running))
    };
    assert_eq!(index.asks().running, 0);
    AT_QUOTE.with(|at| *at.borrow_mut() = Some(watching));
    let census = index.census();
    AT_QUOTE.with(|at| *at.borrow_mut() = None);
    assert_eq!(census.pools.len(), 2, "both pools in the census");
    let seen = seen.borrow();
    assert!(seen.len() >= 2, "{} quotes in the census", seen.len());
    assert!(
        seen.iter().all(|running| *running == 1),
        "asks running at the census's quotes: {seen:?}"
    );
    assert_eq!(index.asks().running, 0);
}

/// Puts the account `account` at `key`, at `slot`, as the feed does, with
/// no boundary after it.
fn put_one(w: &mut Writer<'_>, f: &mut IndexFollower, key: Address, account: &Account, slot: u64) {
    let write = write(key, account, slot);
    let role = f.role(&write);
    let put = w.put(write.clone(), role, Origin::Feed);
    f.written(w, &put, &write);
}

/// What the module of the pool at `key` quotes for `amount` of `input` on
/// `accounts`.
fn priced(accounts: &dyn Accounts, key: Address, input: Address, amount: u64) -> u64 {
    asked(accounts, key, input, amount).unwrap()
}

/// [`priced`], or why the pool refuses.
fn asked(
    accounts: &dyn Accounts,
    key: Address,
    input: Address,
    amount: u64,
) -> Result<u64, Refusal> {
    let pool = KIT_VAULTS.open(&Candidate::account(key), accounts)?;
    let quoted = pool.quote(&Query {
        accounts,
        clock: &dad_testkit::CLOCK,
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })?;
    Ok(quoted.amount)
}

/// **A pool asleep is priced on a state of one moment, or not at all.**
/// The store has no room and the pool is asleep. With nothing written
/// since the boundary, a reader is answered on the state it opens from
/// the store, as it was then. A transaction then writes the pool's base
/// vault; a reader that reaches the pool now is told it is not held for
/// this request (its own account named, its quote refused), and the
/// writer, asked, publishes it at the boundary that follows the
/// transaction's quote vault: priced on the swap's state (red: the reader
/// mid-transaction priced the new base vault with the old quote vault, a
/// state the chain never had).
#[test]
fn a_pool_asleep_is_priced_on_a_state_of_one_moment_or_not_at_all() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (base, quote) = (mint(1), mint(2));
    let a = VaultsSpec::new(
        address("forget pool of one moment"),
        base,
        quote,
        [1_000_000_000, 1_000_000_000],
    );
    a.put(&mut chain);
    feed(&mut w, &mut f, &chain, &keys_of(&a), 100);
    assert!(!store.room());
    let ib = index.mint(&base).unwrap();
    let mut edges = Edges::new();
    assert_eq!(index.edges(ib, &mut edges), 1);
    let at = edges[0].pool;
    // The chain after a swap of base for quote, and the two mixed.
    let amount = 1_000_000;
    let s = a.state;
    let new_base = token_account(&s.base, &a.key, 1_100_000_000, &TOKEN_PROGRAM);
    let new_quote = token_account(&s.quote, &a.key, 909_090_910, &TOKEN_PROGRAM);
    let mut after_chain = chain.clone();
    after_chain.put(s.base_vault, new_base.clone());
    after_chain.put(s.quote_vault, new_quote.clone());
    let mut mixed_chain = chain.clone();
    mixed_chain.put(s.base_vault, new_base.clone());
    let (before, after, mixed) = (
        priced(&chain, a.key, base, amount),
        priced(&after_chain, a.key, base, amount),
        priced(&mixed_chain, a.key, base, amount),
    );
    assert!(mixed != before && mixed != after);
    // Nothing written since the boundary: woken, of its moment.
    let woken = index.pool(at).unwrap();
    assert_eq!(*woken.held().status, Status::Trades);
    assert_eq!(quote_of(&woken, base, amount), Ok(before));
    // The transaction's first write; a reader reaches the pool.
    w.slot(&SlotSeen {
        slot: 101,
        parent: None,
        status: SlotStatus::Processed,
    });
    put_one(&mut w, &mut f, s.base_vault, &new_base, 101);
    let mid = index.pool(at).unwrap();
    assert_eq!(
        *mid.held().status,
        Status::Missing(a.key),
        "not held for it"
    );
    assert_eq!(quote_of(&mid, base, amount), Err(Refusal::NotHeld(a.key)));
    // The second write, the boundary: published, as asked.
    put_one(&mut w, &mut f, s.quote_vault, &new_quote, 101);
    f.boundary(&mut w);
    let end = index.pool(at).unwrap();
    assert_eq!(*end.held().status, Status::Trades);
    assert_eq!(quote_of(&end, base, amount), Ok(after));
    // What the first reader holds is still of its moment.
    assert_eq!(quote_of(&woken, base, amount), Ok(before));
}

/// What `pin` quotes for `amount` of `input`.
fn quote_of(pin: &IndexPin, input: Address, amount: u64) -> Result<u64, Refusal> {
    let held = pin.held();
    held.pool
        .quote(&Query {
            accounts: held.accounts,
            clock: &dad_testkit::CLOCK,
            input,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .map(|q| q.amount)
}

/// **A pool asleep whose status a write changes moves its mints'
/// epochs**, as a pool published does: the store has no room and the
/// pool is asleep; its account written as stopped, the boundary opens it
/// on the writer's thread and finds it stopped: both epochs move, and a
/// reader is answered stopped. Written again as it is, nothing moves
/// (red: no epoch moved, a cache that keeps what it found by the epochs
/// serving it as trading).
#[test]
fn a_pool_asleep_that_stops_moves_its_mints_epochs() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let a = VaultsSpec::new(
        address("forget pool that stops"),
        mint(1),
        mint(2),
        [1_000_000_000, 1_000_000_000],
    );
    a.put(&mut chain);
    feed(&mut w, &mut f, &chain, &keys_of(&a), 100);
    let (ib, iq) = (index.mint(&mint(1)).unwrap(), index.mint(&mint(2)).unwrap());
    let epochs = |index: &Index| [index.epoch(ib), index.epoch(iq)];
    let was = epochs(&index);
    assert_eq!(status(&index.census(), &a.key), Some(Status::Trades));
    a.stopped(true).put(&mut chain);
    feed(&mut w, &mut f, &chain, &[a.key], 101);
    let now = epochs(&index);
    assert!(now[0] != was[0] && now[1] != was[1], "{was:?} -> {now:?}");
    assert!(matches!(
        status(&index.census(), &a.key),
        Some(Status::Stopped(_))
    ));
    feed(&mut w, &mut f, &chain, &[a.key], 102);
    assert_eq!(epochs(&index), now, "as it was: nothing moves");
}

/// **What a pool never opened is said to pay at most follows every
/// account it reads.** Listed asleep for want of room, one of its vaults
/// then doubles, written alone, held by value or shared by many pools: at
/// each step, what it is said to pay is at least what it pays, or not
/// known (red: its account alone marked it, and the vault's old answer
/// stood below what the pool paid, so a search passed it over).
#[test]
fn what_a_pool_with_no_room_pays_at_most_follows_the_accounts_it_reads() {
    for (shared, rates) in [(false, false), (true, false), (false, true), (true, true)] {
        let settings = IndexSettings {
            rates,
            ..IndexSettings::default()
        };
        let (store, index, _, ledger) = parts_of(1, 1 << 20, 4, &settings);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let (base, quote) = (mint(1), mint(2));
        let a = VaultsSpec::new(
            address("forget pool never opened"),
            base,
            quote,
            [1_000_000_000, 1_000_000_000],
        )
        .shared(shared);
        // Shared, its vaults are held for the pool beside it that names them.
        let s = a.state;
        let mut keys = keys_of(&a);
        if shared {
            let beside = VaultsSpec::new(
                address("forget pool beside it"),
                base,
                quote,
                [1_000_000_000, 1_000_000_000],
            )
            .vaults(s.base_vault, s.quote_vault);
            keys.insert(1, beside.put(&mut chain));
        }
        a.put(&mut chain);
        timed(&mut w, &mut f, &mut chain, &keys, 100);
        let from = index.mint(&base).unwrap();
        let amount = 10_000;
        let most = |index: &Index| Market::spot(index, PoolId(0), from).ceiling(amount);
        let pays = priced(&chain, a.key, base, amount);
        let first = most(&index);
        assert!(
            first.is_some_and(|most| most >= pays),
            "shared {shared}, rates {rates}: {first:?} < {pays}"
        );
        for (slot, held) in [
            (101, 2_000_000_000),
            (102, 1_000_000_000),
            (103, 4_000_000_000),
        ] {
            let vault = token_account(&s.quote, &a.key, held, &TOKEN_PROGRAM);
            chain.put(s.quote_vault, vault);
            feed(&mut w, &mut f, &chain, &[s.quote_vault], slot);
            let pays = priced(&chain, a.key, base, amount);
            let said = format!("shared {shared}, rates {rates}, slot {slot}");
            let most = most(&index);
            assert!(
                most.is_none_or(|most| most >= pays),
                "{said}: {most:?} < {pays}"
            );
            assert!(shared || most.is_some(), "{said}: its own, opened again");
            assert_eq!(part(&ledger, "index.states").0, 0, "{said}: asleep");
        }
    }
}

/// **An account many pools asleep are priced from opens a few of them
/// again a slot, however often it is written**: 300 pools with no room hold
/// the same two vaults, one written alone at every slot, twice in each. No
/// slot opens more than 64 again, none is ever said to pay less than it
/// does, each has its turn; and once the vault rests, what each pays is
/// known within the slots it takes to open them all (red: each write opened
/// all 300 at its boundary).
#[test]
fn an_account_many_pools_asleep_read_opens_a_few_again_a_slot() {
    const POOLS: usize = 300;
    const A_SLOT: usize = 64;
    let (store, index, _, ledger) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (base, quote) = (mint(1), mint(2));
    let spec = |n: usize| {
        let key = address(&format!("forget pool of one vault {n}"));
        VaultsSpec::new(key, base, quote, [1 << 30, 1 << 30])
    };
    let s = spec(0).state;
    let mut keys = keys_of(&spec(0));
    for n in 0..POOLS {
        let pool = spec(n).vaults(s.base_vault, s.quote_vault);
        keys.push(pool.put(&mut chain));
    }
    timed(&mut w, &mut f, &mut chain, &keys, 100);
    let from = index.mint(&base).unwrap();
    let amount = 10_000;
    // The pools whose ceiling is known, each held to what it pays now.
    let known = |chain: &Chain| {
        let pays = priced(chain, spec(0).key, base, amount);
        let mosts = (0..POOLS as u32)
            .filter_map(|n| Market::spot(&*index, PoolId(n), from).ceiling(amount));
        mosts.inspect(|most| assert!(*most >= pays)).count()
    };
    assert_eq!(known(&chain), POOLS);
    let mut held = 1u64 << 30;
    for slot in 101..111 {
        let mut opened = 0;
        for _ in 0..2 {
            held += 1 << 28;
            let vault = token_account(&s.quote, &spec(0).key, held, &TOKEN_PROGRAM);
            chain.put(s.quote_vault, vault);
            feed(&mut w, &mut f, &chain, &[s.quote_vault], slot);
            opened += known(&chain);
        }
        assert_eq!(opened, A_SLOT, "slot {slot}");
    }
    let turns = (POOLS.div_ceil(A_SLOT)) as u64;
    for slot in 111..111 + turns {
        feed(&mut w, &mut f, &chain, &[], slot);
    }
    assert_eq!(known(&chain), POOLS, "each had its turn");
    assert_eq!(part(&ledger, "index.states").0, 0, "asleep");
}

/// **An account many pools published are priced from publishes a bounded few
/// of them again for one write**: 300 pools with their states hold the same
/// two vaults, one written alone, with 40 to be published again at once at
/// most. The write leaves 40 states at its boundary, and the 64 of the line
/// a slot opens; every pool answers a reader on the vault as written, a
/// state or none, none is ever said to pay less than it does, and once the
/// vault rests all have their states again (red: the write published all
/// 300 at its boundary).
#[test]
fn an_account_many_pools_published_read_publishes_a_bounded_few_at_once() {
    const POOLS: usize = 300;
    const MOST: usize = 40;
    const A_SLOT: usize = 64;
    let settings = IndexSettings {
        moved_most: MOST,
        ..IndexSettings::default()
    };
    let (store, index, _, ledger) = parts_of(64 << 20, 1 << 20, 4, &settings);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (base, other) = (mint(1), mint(2));
    let spec = |n: usize| {
        let key = address(&format!("published on one vault {n}"));
        VaultsSpec::new(key, base, other, [1 << 30, 1 << 30])
    };
    let s = spec(0).state;
    let mut keys = keys_of(&spec(0));
    for n in 0..POOLS {
        let pool = spec(n).vaults(s.base_vault, s.quote_vault);
        keys.push(pool.put(&mut chain));
    }
    timed(&mut w, &mut f, &mut chain, &keys, 100);
    let states = || part(&ledger, "index.states").0;
    assert_eq!(states(), POOLS as u64, "each its state");
    let from = index.mint(&base).unwrap();
    let amount = 10_000;
    let mut held = 1u64 << 30;
    for slot in 101..104 {
        held += 1 << 28;
        let vault = token_account(&s.quote, &spec(0).key, held, &TOKEN_PROGRAM);
        chain.put(s.quote_vault, vault);
        // Written four times before the boundary: no more for that.
        feed(&mut w, &mut f, &chain, &[s.quote_vault; 4], slot);
        assert_eq!(states(), (MOST + A_SLOT) as u64, "slot {slot}");
        let pays = priced(&chain, spec(0).key, base, amount);
        for n in 0..POOLS as u32 {
            let most = Market::spot(&*index, PoolId(n), from).ceiling(amount);
            assert!(most.is_none_or(|most| most >= pays), "slot {slot}, {n}");
        }
        // One that kept its state, and one let go, opened as it is asked.
        if slot == 103 {
            for at in [0, POOLS as u32 - 1].map(PoolId) {
                let quoted = quote(&index, at, base, amount).unwrap();
                assert_eq!(quoted.amount, pays, "{at:?}");
            }
        }
    }
    for slot in 104..104 + POOLS.div_ceil(A_SLOT) as u64 {
        feed(&mut w, &mut f, &chain, &[], slot);
    }
    assert_eq!(states(), POOLS as u64, "each had its turn");
}

/// **The rates and the middles the writer keeps, pool by pool, are those of
/// an index made whole on the same chain**, whichever pools of two busy
/// mints are written, close, open again or come, some neighbours having two
/// pools and some dozens: the same neighbours, each as deep, its bound
/// within a tenth (that of several pools as one moves with the order they
/// are joined in), no pool paying over it, and every neighbour the two
/// share with its rates in either.
#[test]
fn a_busy_mints_rates_kept_pool_by_pool_are_those_made_whole() {
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let busy = [mint(9_800), mint(9_801)];
    // Of each: forty neighbours the other has too, four of them with dozens
    // of its pools; then those that come, one a round.
    let spec = |n: usize| {
        let other = if n < 80 { n / 2 } else { n % 4 };
        let other = if n < 700 { other } else { 50 + n / 2 };
        let key = address(&format!("kept rate pool {n}"));
        VaultsSpec::new(key, busy[n % 2], mint(7_000 + other), [1 << 40, 1 << 40])
    };
    let mut at = 9u64;
    let mut next = |under: u64| {
        at = at.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (at >> 33) % under
    };
    let mut chain = Chain::new();
    let mut specs: Vec<VaultsSpec> = (0..700).map(spec).collect();
    for spec in &specs {
        spec.put(&mut chain);
    }
    let all = |specs: &[VaultsSpec]| specs.iter().flat_map(keys_of).collect::<Vec<_>>();
    let rates_of = |index: &Index, of: &Address| {
        let rates = index.rates(index.mint(of).unwrap()).expect("its rates");
        let mut out = BTreeMap::new();
        for (at, other) in rates.ids.iter().enumerate() {
            assert_eq!(rates.rates[at].other, *other);
            out.insert(index.mint_key(*other), rates.rates[at]);
        }
        assert_eq!((out.len(), rates.ids.len()), (rates.rates.len(), out.len()));
        out
    };
    let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
    let (mut w, mut f) = (store.writer().unwrap(), index.follower().unwrap());
    timed(&mut w, &mut f, &mut chain, &all(&specs), 10);
    timed(&mut w, &mut f, &mut chain, &[], 11);
    timed(&mut w, &mut f, &mut chain, &[], 12);
    let mut closed = BTreeSet::new();
    for round in 0..40u64 {
        let mut written = Vec::new();
        for _ in 0..next(20) {
            let spec = &specs[next(specs.len() as u64) as usize];
            let s = spec.state;
            if closed.remove(&spec.key) {
                spec.put(&mut chain);
                written.extend(keys_of(spec));
            } else if next(5) == 0 {
                closed.insert(spec.key);
                chain.put(
                    spec.key,
                    dad_testkit::accounts::account(Address::default(), Vec::new(), 0),
                );
                written.push(spec.key);
            } else {
                let held = 1 << (20 + next(25));
                let (vault, mint) =
                    [(s.base_vault, s.base), (s.quote_vault, s.quote)][next(2) as usize];
                chain.put(vault, token_account(&mint, &spec.key, held, &TOKEN_PROGRAM));
                written.push(vault);
            }
        }
        if round % 3 == 0 {
            let come = spec(specs.len());
            come.put(&mut chain);
            written.extend(keys_of(&come));
            specs.push(come);
        }
        let slot = 20 + round * 2;
        timed(&mut w, &mut f, &mut chain, &written, slot);
        timed(&mut w, &mut f, &mut chain, &[], slot + 1);
        let (store, whole, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
        let (mut w, mut f) = (store.writer().unwrap(), whole.follower().unwrap());
        for (slot, keys) in [(slot, all(&specs)), (slot + 1, Vec::new())] {
            timed(&mut w, &mut f, &mut chain, &keys, slot);
        }
        whole.settle();
        timed(&mut w, &mut f, &mut chain, &[], slot + 2);
        let [a, b] = busy.map(|of| {
            let (kept, made) = (rates_of(&index, &of), rates_of(&whole, &of));
            assert!(kept.keys().eq(made.keys()), "round {round}");
            for (other, rate) in &kept {
                for (out, input) in [(true, of), (false, *other)] {
                    let made = &made[other];
                    assert_eq!(rate.leg_depth(out), made.leg_depth(out));
                    for amount in [1_000u64, 1 << 25, 1 << 33, 1 << 42] {
                        let (bound, made) =
                            (rate.leg_bound(out, amount), made.leg_bound(out, amount));
                        assert!(bound.abs_diff(made) <= 8 + made / 10, "{bound} {made}");
                        let pools = (specs.iter())
                            .filter(|s| !closed.contains(&s.key))
                            .filter(|s| s.state.base == of && s.state.quote == *other);
                        for spec in pools {
                            let pays = asked(&chain, spec.key, input, amount).unwrap_or(0);
                            assert!(pays <= bound, "round {round}: {pays} over {bound}");
                        }
                    }
                }
            }
            kept
        });
        let ids = busy.map(|of| index.mint(&of).unwrap());
        let middles = index.middles_of(ids[0], ids[1]).expect("their middles");
        let shared: BTreeSet<Address> = a.keys().filter(|m| b.contains_key(m)).copied().collect();
        let of: Vec<Address> = middles.ids.iter().map(|m| index.mint_key(*m)).collect();
        assert_eq!(of.iter().copied().collect::<BTreeSet<_>>(), shared);
        assert!(middles.ids.is_sorted() && of.len() == shared.len());
        for (at, other) in of.iter().enumerate() {
            let (id, low, high) = middles.at(at);
            let (low, high) = if ids[0] < ids[1] {
                (low, high)
            } else {
                (high, low)
            };
            assert_eq!((id, low, high), (middles.ids[at], &a[other], &b[other]));
        }
    }
    assert!(closed.len() > 5);
}

/// **What pools pay is worked out for a busy mint's rates no longer than
/// the time a slot gives it**: with none, the pools of a busy mint written
/// have none of their spots worked out by the writer, slot after slot, and
/// each rate bounds what its pool pays, whatever that is; asked to settle,
/// the writer works them all out, and the rates are those of an index with
/// no bound.
#[test]
fn a_busy_mints_rates_take_no_longer_than_their_time_and_bound_what_is_left() {
    let made = |rates_time| {
        let settings = IndexSettings {
            rates: true,
            rates_time,
            ..IndexSettings::default()
        };
        let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
        let mut f = index.follower().unwrap();
        let busy = mint(9_700);
        let mut chain = Chain::new();
        let specs: Vec<VaultsSpec> = (0..=dad_search::market::BUSY)
            .map(|n| {
                let key = address(&format!("late rate pool {n}"));
                VaultsSpec::new(key, busy, mint(6_500 + n), [1 << 40, 1 << 40])
            })
            .collect();
        let mut keys = Vec::new();
        for spec in &specs {
            spec.put(&mut chain);
            keys.extend(keys_of(spec));
        }
        let mut w = store.writer().unwrap();
        for (slot, keys) in [(10, &keys[..]), (11, &[]), (12, &[])] {
            timed(&mut w, &mut f, &mut chain, keys, slot);
        }
        let ib = index.mint(&busy).unwrap();
        let late = (index.rates_work().spots, index.rates(ib).unwrap());
        index.settle();
        timed(&mut w, &mut f, &mut chain, &[], 13);
        let settled = (index.rates_work().spots, index.rates(ib).unwrap());
        (late, settled)
    };
    let ((none, late), (some, settled)) = made(std::time::Duration::ZERO);
    let ((all, whole), _) = made(std::time::Duration::MAX);
    let amount = 1_000_000;
    let bounds = |rates: &dad_search::market::Rates| -> Vec<u64> {
        let both =
            |r: &dad_search::market::Rate| [r.leg_bound(true, amount), r.leg_bound(false, amount)];
        rates.rates.iter().flat_map(both).collect()
    };
    assert_eq!(none, 0, "none worked out with no time");
    assert!(some >= dad_search::market::BUSY as u64 && all >= some);
    assert_eq!(late.ids, whole.ids, "every neighbour has its rate");
    let (late, whole) = (bounds(&late), bounds(&whole));
    assert!(late.iter().zip(&whole).all(|(late, whole)| late > whole));
    assert_eq!(bounds(&settled), whole);
}

/// **A pool asleep priced from accounts another pool wanted first is told
/// their writes once the store forgot that pool**: it wants them itself, as
/// a pool published does; held by value or read live, the other forgotten
/// open or closed on chain first (red: they went with the other, no write
/// of them was told, and its ceiling stayed a quarter of what it paid).
#[test]
fn a_pool_asleep_keeps_the_accounts_it_is_priced_from() {
    for (closed, live) in [(false, false), (true, false), (false, true), (true, true)] {
        let said = format!("closed {closed}, live {live}");
        let registry = match live {
            true => registry(),
            false => Arc::new(Registry::new([&Unnamed as &'static dyn Venue]).unwrap()),
        };
        let (store, index, _, _) = parts_in(registry, 1, 1 << 20, 4, &IndexSettings::default());
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let (base, quote) = (mint(1), mint(2));
        let spec = |name: &str| VaultsSpec::new(address(name), base, quote, [1 << 30, 1 << 30]);
        // The store tells of a pool forgotten by the first address of what
        // goes with it: not one of the vaults, which reaches who reads it.
        let wants = (0..)
            .map(|n| spec(&format!("forget pool that wants {n}")).shared(!live))
            .find(|p| p.key < p.state.base_vault.min(p.state.quote_vault))
            .unwrap();
        let s = wants.state;
        let asleep = spec("forget pool that sleeps")
            .shared(true)
            .vaults(s.base_vault, s.quote_vault);
        wants.put(&mut chain);
        asleep.put(&mut chain);
        timed(&mut w, &mut f, &mut chain, &[wants.key, base, quote], 100);
        // Asked for by a reader, published whatever the room.
        drop(index.pool(PoolId(0)));
        feed(&mut w, &mut f, &chain, &[], 101);
        let vaults = [s.base_vault, s.quote_vault];
        feed(&mut w, &mut f, &chain, &vaults, 102);
        // The oldest goes first, a step at a time: the pool that wants.
        let mut slot = 100 + 64 * 40;
        timed(&mut w, &mut f, &mut chain, &[asleep.key, base, quote], slot);
        let from = index.mint(&base).unwrap();
        let amount = 10_000;
        let most = || Market::spot(&*index, PoolId(1), from).ceiling(amount);
        assert!(most().is_some(), "{said}");
        if closed {
            slot += 1;
            let gone = Account {
                lamports: 0,
                data: Vec::new().into(),
                ..wants.account()
            };
            put_one(&mut w, &mut f, wants.key, &gone, slot);
            f.boundary(&mut w);
        }
        loop {
            let gone = sweep(&mut w, &mut f, 1);
            assert!(!gone.is_empty(), "{said}: the sweep went dry");
            let whole = |v: &Evicted| v.unit == UnitId(0) && v.class == Class::Own;
            if gone.iter().any(whole) {
                break;
            }
        }
        assert!(index.census().pool(&asleep.key).is_some(), "{said}");
        let vault = token_account(&s.quote, &wants.key, 1 << 32, &TOKEN_PROGRAM);
        chain.put(s.quote_vault, vault);
        feed(&mut w, &mut f, &chain, &[s.quote_vault], slot + 1);
        // Read live, not known since the write; by value, opened again.
        let (most, pays) = (most(), priced(&chain, asleep.key, base, amount));
        assert!(
            most.is_none_or(|most| most >= pays),
            "{said}: {most:?} < {pays}"
        );
        assert!(live || most.is_some(), "{said}: held for it");
    }
}

/// **A busy mint's rates are never under what a pool asleep pays while it
/// waits its turn to be opened again**: 300 pools of a busy mint, each with
/// a coin of its own, are priced from one account, which moves so that each
/// pays four times what it did; from the next slot on every rate holds
/// (red: the ceilings went and the rates stayed, for as many slots as the
/// line was long).
#[test]
fn the_rates_let_go_of_the_pools_asleep_that_wait_their_turn() {
    const POOLS: usize = 300;
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let (store, index, _, _) = parts_of(1, 1 << 20, 4, &settings);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let busy = mint(9_300);
    let spec = |n: usize| {
        let key = address(&format!("forget pool in line {n}"));
        VaultsSpec::new(key, busy, mint(10 + n), [1 << 30, 1 << 30])
    };
    let feed_key = spec(0).state.base_vault;
    let mut keys = Vec::new();
    for n in 0..POOLS {
        let pool = spec(n).vaults(feed_key, spec(n).state.quote_vault);
        pool.put(&mut chain);
        keys.extend(keys_of(&pool));
    }
    timed(&mut w, &mut f, &mut chain, &keys, 100);
    for slot in 101..104 {
        timed(&mut w, &mut f, &mut chain, &[], slot);
    }
    let id = index.mint(&busy).unwrap();
    // The least of the rates out, of all the coins, against what each pays.
    let least = || {
        let rates = index.rates(id).expect("a busy mint's rates");
        assert_eq!(rates.rates.len(), POOLS);
        (rates.rates.iter().map(|r| f64::from(r.out[0].rate))).fold(f64::INFINITY, f64::min)
    };
    let pays = |chain: &Chain| priced(chain, spec(0).key, busy, 1_000_000) as f64 / 1e6;
    let was = least();
    assert!(was >= pays(&chain) && was < 2.0 * pays(&chain), "{was}");
    let held = token_account(&busy, &spec(0).key, 1 << 28, &TOKEN_PROGRAM);
    chain.put(feed_key, held);
    timed(&mut w, &mut f, &mut chain, &[feed_key], 110);
    let pays = pays(&chain);
    assert!(pays > 3.0 * was);
    for slot in 111..120 {
        timed(&mut w, &mut f, &mut chain, &[], slot);
        assert!(least() >= pays, "slot {slot}: {} < {pays}", least());
    }
    assert!(least() < 2.0 * pays, "each opened again, and known");
}

/// **What a pool asleep keeps, and what the writer keeps of pairs and of
/// pools forgotten, are counted** in the part of the pools: a pool listed
/// asleep at itself, what is kept of it with the live cells of its two
/// mints, and its pair; published, what was kept credited; its state let
/// go, kept again, with the cells its state read live (none); gone whole,
/// only its address with its mints; beside them, at each step, what the
/// writer's places and entries hold (red: what is kept of a pool asleep
/// not counted).
#[test]
fn what_a_pool_asleep_keeps_is_counted() {
    let (store, index, _, ledger) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let a = VaultsSpec::new(
        address("forget pool counted"),
        mint(1),
        mint(2),
        [10_000, 10_000],
    );
    a.put(&mut chain);
    feed(&mut w, &mut f, &chain, &keys_of(&a), 100);
    let pools = |ledger: &Ledger| part(ledger, "index.pools");
    let asleep = ASLEEP_BYTES + 2 * LIVE_BYTES;
    assert_eq!(
        pools(&ledger),
        (1, f.held() + asleep + PAIR_BYTES),
        "asleep"
    );
    let at = number(&index, &a.key).unwrap();
    feed(&mut w, &mut f, &chain, &[], 101);
    assert_eq!(part(&ledger, "index.states").0, 1, "published");
    assert_eq!(pools(&ledger), (1, f.held() + PAIR_BYTES));
    // The head moves on; the sweep lets its state go first.
    feed(&mut w, &mut f, &chain, &[], 100 + 64 * 20);
    let report = ledger.report();
    assert_eq!(
        report.part("index.states").unwrap().oldest_slots,
        Some(64 * 20),
        "the state's age, its pool's"
    );
    let mut classes = Vec::new();
    while !classes.contains(&Class::State) {
        let gone = sweep(&mut w, &mut f, 1);
        assert!(!gone.is_empty(), "the sweep went dry");
        classes.extend(
            gone.iter()
                .filter(|v| v.unit == UnitId(place(at)))
                .map(|v| v.class),
        );
    }
    f.boundary(&mut w);
    assert_eq!(part(&ledger, "index.states").0, 0);
    assert_eq!(
        pools(&ledger),
        (1, f.held() + ASLEEP_BYTES + PAIR_BYTES),
        "its state let go: what is kept, its state having read no cell live"
    );
    while index.census().pool(&a.key).is_some() {
        sweep(&mut w, &mut f, 4_096);
        f.boundary(&mut w);
    }
    feed(&mut w, &mut f, &chain, &[], 100 + 64 * 21);
    assert_eq!(pools(&ledger), (0, f.held() + FORGOT_BYTES), "gone whole");
}

/// **A pool written again before the boundary that would let its entry go
/// keeps it**: the store forgets a pool whole, and the feed writes its
/// accounts again before the next boundary. At that boundary it is in
/// memory again under its number, its place given to no other pool after
/// (red: its entry let go all the same, the pool gone from memory as it
/// comes back, and its place given to the next pool).
#[test]
fn a_pool_written_again_before_the_boundary_keeps_its_place() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let a = VaultsSpec::new(
        address("forget pool back"),
        mint(1),
        mint(2),
        [10_000, 10_000],
    );
    let b = VaultsSpec::new(
        address("forget pool next"),
        mint(3),
        mint(4),
        [10_000, 10_000],
    );
    a.put(&mut chain);
    b.put(&mut chain);
    feed(&mut w, &mut f, &chain, &keys_of(&a), 100);
    let at = number(&index, &a.key).unwrap();
    let slot = forget_whole(&mut w, &mut f, &chain, &[], place(at), 200);
    // Written again, then the boundary.
    feed(&mut w, &mut f, &chain, &keys_of(&a), slot);
    assert_eq!(
        number(&index, &a.key),
        Some(at),
        "in memory, under its number"
    );
    feed(&mut w, &mut f, &chain, &keys_of(&b), slot + 1);
    let next = number(&index, &b.key).unwrap();
    assert_ne!(place(next), place(at), "its place is its own");
    assert_eq!(number(&index, &a.key), Some(at));
}

/// **A place whose lives are spent waits for the asks that began before,
/// and is then given back.** An ask holds the number of a pool at its
/// place's first life. The pool comes and goes sixteen times, each time
/// at the place it left, and spends it. While the ask runs, across 200
/// boundaries and 40 pools that come and go, the place is given to no
/// pool: the pool, back, takes another, and the number held answers
/// none. Once spent the place is counted in the part of the pools, as
/// every place is, and reported. An ask that began after the place
/// was spent does not hold it back: once the first ends, the next
/// boundary gives it back, its lives started again, and the next pool
/// takes it at its first life; once no ask runs, no place waits. The
/// bounds of the places are reported beside them (red: the place given
/// back without waiting, the number held answering another pool; never
/// given back; not reported; the places'
/// bound not reported).
#[test]
fn a_spent_place_waits_for_the_asks_before_it_and_is_given_back() {
    let (store, index, _, ledger) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let a = VaultsSpec::new(
        address("forget pool of lives"),
        mint(1),
        mint(2),
        [10_000, 10_000],
    );
    a.put(&mut chain);
    let mut slot = 100;
    let mut places = Vec::new();
    let mut held = None;
    let mut first = None;
    for _ in 0..16 {
        feed(&mut w, &mut f, &chain, &keys_of(&a), slot);
        let at = number(&index, &a.key).unwrap();
        places.push(place(at));
        if held.is_none() {
            // The ask begins, and reads the pool's number from its pair.
            first = Some(Reading::new(&*index));
            let (i1, i2) = (index.mint(&mint(1)).unwrap(), index.mint(&mint(2)).unwrap());
            let mut edges = Edges::new();
            assert_eq!(index.pair(i1, i2, &mut edges), 1);
            assert_eq!(edges[0].pool, at);
            held = Some(at);
        }
        slot = forget_whole(&mut w, &mut f, &chain, &[], place(at), slot + 64);
        // The boundary that gives the place up.
        feed(&mut w, &mut f, &chain, &[], slot);
        slot += 1;
    }
    let held = held.unwrap();
    assert!(places.iter().all(|p| *p == places[0]), "{places:?}");
    assert_eq!(held.0 >> POOL_PLACE_BITS, 0, "the first life's number");
    let spent = || {
        let mut text = dad_metrics::Text::new("dad_router_");
        index.report(&mut text);
        let text = text.finish().unwrap();
        let line = text
            .lines()
            .find(|l| l.starts_with("dad_router_index_places_spent "))
            .unwrap()
            .to_string();
        (line, text)
    };
    // Read now, held after the wait.
    let spent_then = (spent().0, part(&ledger, "index.pools"), f.held());
    // An ask that begins now, after the place was spent.
    let later = Reading::new(&*index);
    // The delay: boundaries, and pools that come and go at other places.
    for n in 0..40 {
        let b = VaultsSpec::new(
            address(&format!("forget pool across the wait {n}")),
            mint(1),
            mint(3 + n),
            [10_000, 10_000],
        );
        b.put(&mut chain);
        feed(&mut w, &mut f, &chain, &keys_of(&b), slot);
        assert!(
            index.pool(held).is_none(),
            "the number held answers {:?}",
            index.pool(held).map(|p| p.held().key)
        );
        let at = number(&index, &b.key).unwrap();
        assert_ne!(place(at), places[0], "pool {n} at the spent place");
        if n % 2 == 0 {
            slot = forget_whole(&mut w, &mut f, &chain, &[], place(at), slot + 64);
        }
        for _ in 0..5 {
            slot += 1;
            feed(&mut w, &mut f, &chain, &[], slot);
        }
    }
    let (line, pools, places_held) = spent_then;
    assert_eq!(
        (line, pools),
        (
            "dad_router_index_places_spent 1".to_string(),
            (0, places_held + FORGOT_BYTES)
        )
    );
    // What the places are bounded by, reported beside them: the places a
    // number can name, and the store's units.
    let text = spent().1;
    for bound in [
        format!("dad_router_index_places_bound {}", 1u64 << POOL_PLACE_BITS),
        format!("dad_router_index_units_bound {}", dad_store::UNITS),
    ] {
        assert!(text.lines().any(|l| *l == bound), "no {bound} in\n{text}");
    }
    assert_eq!(1u64 << POOL_PLACE_BITS, 268_435_456);
    // Back, the pool takes another place.
    feed(&mut w, &mut f, &chain, &keys_of(&a), slot);
    let back = number(&index, &a.key).unwrap();
    assert_ne!(place(back), places[0]);
    assert!(index.pool(held).is_none());
    // The first ask ends; the one that began after the spend still runs.
    drop(first);
    slot += 1;
    feed(&mut w, &mut f, &chain, &[], slot);
    let c = VaultsSpec::new(
        address("forget pool at the place given back"),
        mint(1),
        mint(60),
        [10_000, 10_000],
    );
    c.put(&mut chain);
    feed(&mut w, &mut f, &chain, &keys_of(&c), slot + 1);
    let at = number(&index, &c.key).unwrap();
    assert_eq!(at, PoolId(places[0]), "the place, its first life again");
    // The places the pools of the wait spent, once no ask runs.
    drop(later);
    feed(&mut w, &mut f, &chain, &[], slot + 2);
    let (line, text) = spent();
    assert_eq!(line, "dad_router_index_places_spent 0", "{text}");
}

/// **The most addresses kept of pools forgotten is said before any pool
/// is forgotten**, as it is kept: a sixteenth of the state tier at what
/// an address takes, 744 on a tier of 2 MiB; the setting where it is
/// fewer; the fewest kept whatever the tier on one too small for them
/// (red: 65,536 said on every tier until the first pool is forgotten).
#[test]
fn the_bound_of_the_addresses_kept_is_said_before_any_pool_is_forgotten() {
    let said = |tier: u64, forgot: usize| {
        let settings = IndexSettings {
            forgot,
            ..IndexSettings::default()
        };
        let (_, index, _, _) = parts_of(tier, 1 << 20, 4, &settings);
        let forgot = index.forgot();
        assert_eq!((forgot.held, forgot.evicted), (0, 0));
        forgot.bound
    };
    let most = IndexSettings::default().forgot;
    assert_eq!((2u64 << 20) / FORGOT_SHARE / FORGOT_BYTES, 744);
    assert_eq!(said(2 << 20, most), 744);
    assert_eq!(said(2 << 20, 100), 100);
    assert_eq!(said(1, most), FORGOT_LEAST as u64);
    assert_eq!(said(256 << 20, most), 65_536);
}

/// **An ask that never ends is seen in what the index reports.** An ask
/// begins and does not end; a pool comes and goes sixteen times at one
/// place, which spends it. The index then says one ask running, one place
/// waiting, an era that moved once and stands, and as many slots waited
/// as the head moved since, boundary after boundary, in what it answers
/// and in the gauges it reports. Once the ask ends the next boundary
/// moves the era, gives the place back and waits for nothing (red: only
/// the asks of the present era counted, none running; a move of the era
/// held back not said, no slot waited).
#[test]
fn an_ask_that_never_ends_is_seen_in_what_the_index_reports() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let a = VaultsSpec::new(
        address("forget pool of a stuck ask"),
        mint(1),
        mint(2),
        [10_000, 10_000],
    );
    a.put(&mut chain);
    assert_eq!(index.asks(), Asks::default());
    let stuck = Reading::new(&*index);
    let mut slot = 100;
    for _ in 0..16 {
        feed(&mut w, &mut f, &chain, &keys_of(&a), slot);
        let at = number(&index, &a.key).unwrap();
        slot = forget_whole(&mut w, &mut f, &chain, &[], place(at), slot + 64);
        feed(&mut w, &mut f, &chain, &[], slot);
    }
    // Spent at this boundary: the era moved once, and the ask holds its
    // next move back.
    let spent_at = index.head();
    assert_eq!(
        index.asks(),
        Asks {
            running: 1,
            era: 1,
            waiting: 1,
            waited_slots: 0
        }
    );
    for _ in 0..50 {
        slot += 7;
        feed(&mut w, &mut f, &chain, &[], slot);
    }
    let waited = index.head() - spent_at;
    assert_eq!(waited, 350);
    assert_eq!(
        index.asks(),
        Asks {
            running: 1,
            era: 1,
            waiting: 1,
            waited_slots: waited
        }
    );
    let mut text = dad_metrics::Text::new("dad_router_");
    index.report(&mut text);
    let text = text.finish().unwrap();
    for line in [
        "dad_router_index_asks_running 1",
        "dad_router_index_asks_era 1",
        "dad_router_index_places_spent 1",
        "dad_router_index_places_wait_slots 350",
    ] {
        assert!(text.lines().any(|l| l == line), "no {line} in\n{text}");
    }
    // The ask ends: the next boundary gives the place back.
    drop(stuck);
    feed(&mut w, &mut f, &chain, &[], slot + 1);
    assert_eq!(
        index.asks(),
        Asks {
            running: 0,
            era: 2,
            waiting: 0,
            waited_slots: 0
        }
    );
}

/// **A small state tier turned over a hundred times refuses nothing, and
/// numbers its pools at as many places as it holds pools.** A store of
/// the router's 1,024 shards on a ledger made as a router's, its state
/// tier 128 KiB, is given new pools of a hub and 64 coins, 16 slots
/// apart, each put with room made first, a boundary and a sweep after
/// each, as the writer's loop does: 30,000, a hundred times as many as
/// the most it holds at once and more (about 280). No account is
/// refused, no part refuses, and the places are the most pools held at
/// once and a few waiting, so that neither the store's units nor the
/// places a number names are reached by pools that come and go, however
/// many; and the addresses kept of the pools that left take a sixteenth
/// of the tier, or the fewest kept whatever the tier (red: places never given back, the spent ones filling the
/// tier and the units table growing with every place; the addresses kept
/// up to their count alone, 65,536 of 176 bytes, filling the tier).
#[test]
fn a_small_tier_turned_over_a_hundred_times_refuses_nothing() {
    let tier = 1 << 17;
    let (store, index, _, ledger) = parts_of(
        tier,
        1 << 20,
        dad_store::RowId::SHARDS,
        &IndexSettings::default(),
    );
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let hub = mint(0);
    let (mut most, mut refused) = (0, Vec::new());
    let mut slot = 1_000;
    for opened in 0..OPENED {
        let spec = VaultsSpec::new(
            address(&format!("forget churned pool {opened}")),
            hub,
            mint(1 + (opened % 64) as usize),
            [10_000_000, 10_000_000],
        );
        let mut chain = Chain::new();
        spec.put(&mut chain);
        slot += 16;
        w.slot(&SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        });
        for key in keys_of(&spec) {
            if let Held::Present(account) = Accounts::get(&chain, &key) {
                let write = write(key, &account, slot);
                let role = f.role(&write);
                let store = w.store();
                let put = w.put_room(write.clone(), role, Origin::Feed, &mut |v| {
                    f.forget(store, v)
                });
                if !put.changed() {
                    refused.push((opened, key));
                }
                f.written(&mut w, &put, &write);
            }
        }
        f.boundary(&mut w);
        sweep(&mut w, &mut f, 4_096);
        most = most.max(part(&ledger, "index.pools").0);
    }
    assert!(OPENED >= 100 * most, "{most} held at most");
    let mut text = dad_metrics::Text::new("dad_router_");
    index.report(&mut text);
    let text = text.finish().unwrap();
    let gauge = |name: &str| -> u64 {
        let line = text
            .lines()
            .find(|l| l.starts_with(&format!("{name} ")))
            .unwrap();
        line.split(' ').nth(1).unwrap().parse().unwrap()
    };
    assert!(
        refused.is_empty() && store.counts().refused == 0,
        "{} of the accounts of {OPENED} pools refused, the first {:?}; parts refusing {:?}",
        refused.len(),
        refused.first(),
        ledger.report().refusing().collect::<Vec<_>>()
    );
    assert_eq!(ledger.report().refusing().count(), 0);
    let places = gauge("dad_router_index_places");
    assert!(
        places <= most + 16,
        "{places} places for {most} pools held at most"
    );
    assert_eq!(gauge("dad_router_index_places_past_units"), 0);
    // The addresses of the pools that left: a sixteenth of the tier, 46
    // here, or the 64 kept whatever the tier.
    let forgot = index.forgot();
    assert_eq!(tier / FORGOT_SHARE / FORGOT_BYTES, 46);
    assert_eq!(forgot.bound, FORGOT_LEAST as u64);
    assert_eq!(forgot.held, forgot.bound);
    assert!(forgot.evicted > 0);
}

/// The pools [`a_small_tier_turned_over_a_hundred_times_refuses_nothing`]
/// opens.
const OPENED: u64 = 30_000;

/// **What an ask holds while the gate is up is not priced once it is
/// down.** A pool of a hub and a coin behind a hole being repaired (or of
/// a slot the chain left); an ask for the pair reaches for its state, and
/// before it is priced the pool's new state is published, its output side
/// halved, and the gate lifted. The ask is answered on the new state, or
/// not at all; never on the one the gate held back, which was never to
/// trade (red: the gate read at the price alone).
fn a_gate_lifted_under_an_ask(dead: bool) {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (hub, two) = (mint(1), mint(2));
    let held = [10_000_000_000, 10_000_000_000];
    let mut a = VaultsSpec::new(address("forget gated a"), hub, two, held);
    a.put(&mut chain);
    timed(&mut w, &mut f, &mut chain, &keys_of(&a), 100);
    let ask = hub_to_two();
    let mut scratch = Scratch::new();
    let answered = |market: &Index, scratch: &mut Scratch| {
        let answer = route::quote(market, &Builds, &ask, None, scratch).ok()?;
        let step = answer.routes[0].steps[0];
        Some((step.amount_out, step.state_slot))
    };
    let calm = answered(&index, &mut scratch).unwrap();
    if dead {
        assert!(w.dead(100));
    } else {
        w.gap(&dad_ingest::Gap {
            last: 100,
            resume: 140,
            cause: dad_ingest::GapCause::Detached,
        });
    }
    f.boundary(&mut w);
    assert!(answered(&index, &mut scratch).is_none(), "behind the gate");
    a.reserves = [20_000_000_000, 5_000_000_000];
    a.put(&mut chain);
    let keys = keys_of(&a);
    let raced = {
        let (w, f, chain) = (&mut w, &mut f, &mut chain);
        let hook = move || {
            timed(w, f, chain, &keys, 141);
            if dead {
                w.alive(100);
            } else {
                w.repaired(140);
            }
            f.boundary(w);
        };
        let racing = Racing {
            index: &index,
            hook: RefCell::new(Some(Box::new(hook))),
            after: Cell::new(0),
            on_hold: true,
        };
        let raced = route::quote(&racing, &Builds, &ask, None, &mut scratch);
        assert!(racing.hook.borrow().is_none(), "never held");
        raced.map(|answer| answer.routes[0].steps[0].amount_out)
    };
    let after = answered(&index, &mut scratch).unwrap();
    assert!(after.0 < calm.0 && after.1 == 141);
    assert!(raced.as_ref().is_ok_and(|out| *out == after.0), "{raced:?}");
}

#[test]
fn a_state_behind_a_hole_is_not_priced_once_the_hole_is_repaired() {
    a_gate_lifted_under_an_ask(false);
}

#[test]
fn a_state_of_a_slot_the_chain_left_is_not_priced_once_it_is_read_again() {
    a_gate_lifted_under_an_ask(true);
}

/// **A pool refused is said by its own address, though it left since**: two
/// pools of a pair, one too small to pay for what is asked; once both are
/// held the small one leaves. The answer lists it, refused, by its address
/// (red: the address asked of the market after the price).
#[test]
fn a_pool_refused_is_listed_by_its_address_though_it_left_since() {
    let (store, index, _, _) = parts(1, 1 << 20);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let (hub, two) = (mint(1), mint(2));
    let held = [10_000_000_000, 10_000_000_000];
    let deep = VaultsSpec::new(address("forget refused deep"), hub, two, held);
    let small = VaultsSpec::new(address("forget refused small"), hub, two, [1 << 40, 1]);
    for spec in [&deep, &small] {
        spec.put(&mut chain);
        timed(&mut w, &mut f, &mut chain, &keys_of(spec), 100);
    }
    let mut edges = Edges::new();
    index.edges(index.mint(&hub).unwrap(), &mut edges);
    let pin = |edge: &dad_search::market::Edge| index.pool(edge.pool).unwrap();
    let at = edges
        .iter()
        .find(|e| pin(e).key() == small.key)
        .unwrap()
        .pool;
    timed(&mut w, &mut f, &mut chain, &[], 101);
    let ask = hub_to_two();
    let mut scratch = Scratch::new();
    let calm = route::quote(&*index, &Builds, &ask, None, &mut scratch).unwrap();
    assert_eq!(calm.refusals.len(), 1);
    assert_eq!(calm.refusals[0].pool, small.key);
    let hook = || {
        left_whole(&mut w, &mut f, &mut chain, &keys_of(&deep), place(at), 200);
    };
    let racing = Racing {
        index: &index,
        hook: RefCell::new(Some(Box::new(hook))),
        after: Cell::new(0),
        on_hold: true,
    };
    let raced = route::quote(&racing, &Builds, &ask, None, &mut scratch).unwrap();
    drop(racing);
    assert!(index.pool(at).is_none(), "it left");
    assert_eq!(raced.refusals.len(), 1);
    assert_eq!(raced.refusals[0].pool, small.key);
}

/// **A busy mint's rate counts a pool missing a mint of its own as
/// paying nothing**: with the rates kept, a busy mint's pool against a
/// coin of Token-2022 whose mint is not held (every quote of the pool
/// reads it: `Missing`, never priced) is counted as paying nothing either
/// way, and a pool of another coin of Token-2022, its mint held, as what
/// it pays.
///
/// Red before: the pool missing its mint counted as paying anything.
#[test]
fn a_busy_mints_rate_counts_a_pool_missing_a_mint_of_its_own_as_paying_nothing() {
    use dad_token::address::TOKEN_2022_PROGRAM;
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let busy = mint(9_000);
    let mut chain = Chain::new();
    let mut keys = Vec::new();
    for n in 0..=dad_search::market::BUSY {
        let spec = VaultsSpec::new(
            address(&format!("rate pool {n}")),
            busy,
            mint(5_000 + n),
            [1 << 40, 1 << 40],
        );
        spec.put(&mut chain);
        keys.extend(keys_of(&spec));
    }
    let (missing, held) = (mint(8_001), mint(8_002));
    for (coin, key) in [(missing, "rate pool missing"), (held, "rate pool held")] {
        let spec = VaultsSpec::new(address(key), busy, coin, [1 << 40, 1 << 40])
            .programs(TOKEN_PROGRAM, TOKEN_2022_PROGRAM);
        spec.put(&mut chain);
        keys.extend(keys_of(&spec));
    }
    chain.forget(&missing);
    timed(&mut w, &mut f, &mut chain, &keys, 10);
    timed(&mut w, &mut f, &mut chain, &[], 11);
    timed(&mut w, &mut f, &mut chain, &[], 12);
    let ib = index.mint(&busy).unwrap();
    assert!(index.degree(ib) > dad_search::market::BUSY);
    let rates = index.rates(ib).expect("a busy mint's rates");
    let rate_of = |coin: Address| {
        let id = index.mint(&coin).unwrap();
        let at = rates.ids.binary_search(&id).expect("a neighbour's rate");
        rates.rates[at]
    };
    let amount = 1_000_000;
    let (lost, kept) = (rate_of(missing), rate_of(held));
    assert!(lost.leg_bound(true, amount) < 16, "{lost:?}");
    assert!(lost.leg_bound(false, amount) < 16, "{lost:?}");
    assert!(kept.leg_bound(true, amount) > amount / 2, "{kept:?}");
    assert!(kept.leg_bound(false, amount) > amount / 2, "{kept:?}");
}

/// **A busy mint's rates cost the writer once a slot, not once a
/// boundary**: a pool of a busy mint written at each of eight boundaries
/// of one slot is read again for the rates at the slot's first boundary
/// (published at once) and once more at the next slot's, which publishes
/// what its last write left; its neighbour's rate is joined again as
/// often. The rates a search reads within the slot are its first
/// boundary's, as before.
///
/// Red before: the writer read the pool again, and joined its
/// neighbour's rate, at each of the eight boundaries.
#[test]
fn a_busy_mints_rates_are_worked_out_once_a_slot_however_many_boundaries_it_has() {
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let busy = mint(9_100);
    let mut chain = Chain::new();
    let mut keys = Vec::new();
    let mut specs = Vec::new();
    for n in 0..=dad_search::market::BUSY {
        let spec = VaultsSpec::new(
            address(&format!("slot rate pool {n}")),
            busy,
            mint(5_500 + n),
            [1 << 40, 1 << 40],
        );
        spec.put(&mut chain);
        keys.extend(keys_of(&spec));
        specs.push(spec);
    }
    timed(&mut w, &mut f, &mut chain, &keys, 10);
    timed(&mut w, &mut f, &mut chain, &[], 11);
    timed(&mut w, &mut f, &mut chain, &[], 12);
    let ib = index.mint(&busy).unwrap();
    assert!(index.degree(ib) > dad_search::market::BUSY);
    assert!(index.rates(ib).is_some(), "a busy mint's rates");
    let s = specs[0].state;
    let coin = s.quote;
    let depth_of = |index: &Index| {
        let rates = index.rates(ib).expect("a busy mint's rates");
        let at = rates
            .ids
            .binary_search(&index.mint(&coin).unwrap())
            .expect("a neighbour's rate");
        rates.rates[at].leg_depth(true)
    };
    let held = |n: u64| (1u64 << 40) - (n << 24);
    let before = index.rates_work();
    for n in 1..=8 {
        let vault = token_account(&coin, &specs[0].key, held(n), &TOKEN_PROGRAM);
        chain.put(s.quote_vault, vault);
        feed(&mut w, &mut f, &chain, &[s.quote_vault], 20);
    }
    // Within the slot: its first boundary's rates.
    assert_eq!(depth_of(&index), held(1));
    let within = index.rates_work();
    timed(&mut w, &mut f, &mut chain, &[], 21);
    // The next slot's first boundary: the last write's.
    assert_eq!(depth_of(&index), held(8));
    let after = index.rates_work();
    let (pools, rates) = (after.pools - before.pools, after.rates - before.rates);
    assert_eq!(
        (within.pools - before.pools, within.rates - before.rates),
        (1, 1),
        "the slot's first boundary alone: {within:?} from {before:?}"
    );
    assert_eq!((pools, rates), (2, 2), "{after:?} from {before:?}");
}

/// **A state's spots and ladders are worked out when they are read, not
/// when it is published**: a pool of a busy mint written at each of eight
/// boundaries of one slot has the spots and the ladders of two of its
/// states worked out, those the rates read (the slot's first, and the last
/// at the next slot's first boundary), and a search reads the same ones as
/// the rates were made of, the spot the pool answers at its state.
///
/// Red before: the ladders of each of the eight states, then their spots,
/// were worked out as it was published.
#[test]
fn a_states_ladders_are_worked_out_when_read_not_at_each_publish() {
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let busy = mint(9_200);
    let mut chain = Chain::new();
    let mut keys = Vec::new();
    let mut specs = Vec::new();
    for n in 0..=dad_search::market::BUSY {
        let spec = VaultsSpec::new(
            address(&format!("ladder pool {n}")),
            busy,
            mint(6_000 + n),
            [1 << 40, 1 << 40],
        );
        spec.put(&mut chain);
        keys.extend(keys_of(&spec));
        specs.push(spec);
    }
    timed(&mut w, &mut f, &mut chain, &keys, 10);
    timed(&mut w, &mut f, &mut chain, &[], 11);
    timed(&mut w, &mut f, &mut chain, &[], 12);
    let ib = index.mint(&busy).unwrap();
    assert!(index.rates(ib).is_some(), "a busy mint's rates");
    let s = specs[0].state;
    let before = index.rates_work();
    for n in 1..=8u64 {
        let vault = token_account(
            &s.quote,
            &specs[0].key,
            (1 << 40) - (n << 24),
            &TOKEN_PROGRAM,
        );
        chain.put(s.quote_vault, vault);
        feed(&mut w, &mut f, &chain, &[s.quote_vault], 20);
    }
    timed(&mut w, &mut f, &mut chain, &[], 21);
    let after = index.rates_work();
    assert_eq!(
        after.ladders - before.ladders,
        2,
        "{after:?} from {before:?}"
    );
    assert_eq!(after.spots - before.spots, 2, "{after:?} from {before:?}");
    // A search reads the ladder the rates were made of: worked out once.
    let id = number(&index, &specs[0].key).expect("the pool written");
    let ladder = Market::ladder(&*index, id, ib);
    assert!(ladder.known(), "{ladder:?}");
    // And the spot: the one of its vaults as last written.
    let pin = index.pool(id).expect("the pool held");
    let clock = Market::clock(&*index).expect("a clock");
    let spot = Market::spot(&*index, id, ib);
    let now = dad_search::market::Spot::of(pin.held().pool, pin.held().accounts, &clock, busy);
    assert!(spot.known());
    assert_eq!(spot, now);
    assert_eq!(index.rates_work(), after);
}

/// **A busy mint's rates follow the accounts its pools read live**: the fee
/// of a neighbour's mint falls, or rises and falls back, with no state of its
/// pool published; from the next slot the rates are those of an index that
/// never saw another fee. So with room for no state, every pool asleep;
/// and once looked at, none is again while nothing moves.
///
/// Red before: they stayed those of the fee the pool was last published at,
/// a bound under what the pool pays, till it was written again.
#[test]
fn a_busy_mints_rates_follow_what_its_pools_read_live() {
    let taxed = mint(6_000);
    let rates_after = |state: u64, fees: &[u16]| {
        let settings = IndexSettings {
            rates: true,
            ..IndexSettings::default()
        };
        let (store, index, _, _) = parts_of(state, 1 << 20, 4, &settings);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let busy = mint(9_300);
        let mut chain = Chain::new();
        chain.put(
            taxed,
            Mint::token_2022(6).with_fee(fees[0], u64::MAX).account(),
        );
        let mut keys = Vec::new();
        for n in 0..=dad_search::market::BUSY {
            let mut spec = VaultsSpec::new(
                address(&format!("taxed pool {n}")),
                busy,
                mint(6_000 + n),
                [1 << 40, 1 << 40],
            );
            if n == 0 {
                spec = spec.programs(TOKEN_PROGRAM, TOKEN_2022_PROGRAM);
            }
            spec.put(&mut chain);
            keys.extend(keys_of(&spec));
        }
        timed(&mut w, &mut f, &mut chain, &keys, 10);
        timed(&mut w, &mut f, &mut chain, &[], 11);
        timed(&mut w, &mut f, &mut chain, &[], 12);
        let mut slot = 20;
        for bps in &fees[1..] {
            chain.put(
                taxed,
                Mint::token_2022(6).with_fee(*bps, u64::MAX).account(),
            );
            timed(&mut w, &mut f, &mut chain, &[taxed], slot);
            timed(&mut w, &mut f, &mut chain, &[], slot + 1);
            slot += 2;
        }
        let looked = index.rates_work().pools;
        for idle in slot..slot + 4 {
            timed(&mut w, &mut f, &mut chain, &[], idle);
        }
        assert_eq!(index.rates_work().pools, looked, "{fees:?}: nothing moved");
        let rates = index
            .rates(index.mint(&busy).unwrap())
            .expect("a busy mint's rates");
        let other = index.mint(&taxed).unwrap();
        *rates
            .rates
            .iter()
            .find(|rate| rate.other == other)
            .expect("its neighbour")
    };
    for state in [64 << 20, 1] {
        let (none, tenth) = (rates_after(state, &[0]), rates_after(state, &[1_000]));
        assert_ne!(none.back, tenth.back);
        assert_eq!(rates_after(state, &[1_000, 0]), none);
        assert_eq!(rates_after(state, &[0, 1_000]), tenth);
        assert_eq!(rates_after(state, &[0, 1_000, 0]), none);
    }
}

/// **An account many pools read live, moving at every slot, costs the rates
/// a few pools a slot, and each pool has its turn**: the fee of a mint of 400
/// pools falls from a tenth to none, then moves by a hundredth of a percent
/// at every slot; no slot reads more than its share of them again, a second
/// boundary of a slot none, and within the slots it takes to look at them
/// all twice the deepest, the last in every list, is counted at the fee as
/// it is.
///
/// Red with nothing read again, or begun again at the first pools at every
/// move: the last kept the rate of the tenth for as long as the fee moved.
#[test]
fn every_pool_of_an_account_that_never_rests_has_its_turn() {
    const POOLS: usize = 400;
    // What a slot looks at, in the books of the two busy mints.
    const A_SLOT: u64 = 2 * 64;
    let (busy, taxed) = (mint(9_300), mint(6_000));
    let fee = |bps: u16| Mint::token_2022(6).with_fee(bps, u64::MAX).account();
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let begun = |bps: u16, chain: &mut Chain| {
        let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
        chain.put(taxed, fee(bps));
        let mut keys = Vec::new();
        for n in 0..POOLS {
            // The last pays twice what any other does.
            let out = if n + 1 == POOLS { 1 << 41 } else { 1 << 40 };
            let spec = VaultsSpec::new(address(&format!("turn {n}")), busy, taxed, [1 << 40, out])
                .programs(TOKEN_PROGRAM, TOKEN_2022_PROGRAM);
            spec.put(chain);
            keys.extend(keys_of(&spec));
        }
        (store, index, keys)
    };
    let rate = |index: &Index| {
        let rates = index.rates(index.mint(&busy).unwrap()).expect("its rates");
        let other = index.mint(&taxed).unwrap();
        *rates.rates.iter().find(|r| r.other == other).unwrap()
    };
    let settled = |bps: u16| {
        let mut chain = Chain::new();
        let (store, index, keys) = begun(bps, &mut chain);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        timed(&mut w, &mut f, &mut chain, &keys, 10);
        for slot in 11..14 {
            timed(&mut w, &mut f, &mut chain, &[], slot);
        }
        rate(&index)
    };
    let (tenth, least) = (settled(1_000), settled(1));
    assert_ne!(tenth.out, least.out);

    let mut chain = Chain::new();
    let (store, index, keys) = begun(1_000, &mut chain);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    timed(&mut w, &mut f, &mut chain, &keys, 10);
    for slot in 11..14 {
        timed(&mut w, &mut f, &mut chain, &[], slot);
    }
    assert_eq!(rate(&index), tenth);
    let mut reached = None;
    for slot in 20..40u64 {
        for bps in [2 + (slot % 2) as u16, 1] {
            let before = index.rates_work().pools;
            chain.put(taxed, fee(bps));
            timed(&mut w, &mut f, &mut chain, &[taxed], slot);
            let read = index.rates_work().pools - before;
            let most = if bps == 1 { 0 } else { A_SLOT };
            assert!(read <= most, "slot {slot}: {read} read again");
        }
        // The side out of the last, which is the deepest alone.
        if reached.is_none() && rate(&index).out[0].rate > tenth.out[0].rate {
            reached = Some(slot);
        }
    }
    let turn = POOLS.div_ceil(64) as u64;
    let reached = reached.expect("its turn never came");
    assert!(reached <= 20 + 2 * turn, "at slot {reached}");
    // At rest, the rates are those of an index that saw one fee.
    for slot in 40..40 + 2 * turn + 2 {
        timed(&mut w, &mut f, &mut chain, &[], slot);
    }
    assert_eq!(rate(&index), least);
    let before = index.rates_work().pools;
    timed(&mut w, &mut f, &mut chain, &[], 60);
    assert_eq!(index.rates_work().pools, before, "and none is left to read");
}

/// **A pool that pays nothing on its own state is read again when its
/// state moves, not at every slot**: a busy mint's pool whose vaults are
/// empty is counted as paying nothing; slots with no write of it read
/// none of its pools again; a write of its vault reads it once.
///
/// Red before: the empty pool read again at each of the eight slots
/// (a refusal of its own state looked at again once a slot, as a mint
/// not held is).
#[test]
fn a_pool_that_pays_nothing_is_read_again_when_its_state_moves_not_each_slot() {
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let busy = mint(9_200);
    let mut chain = Chain::new();
    let mut keys = Vec::new();
    let mut specs = Vec::new();
    for n in 0..=dad_search::market::BUSY {
        let reserves = if n == 0 { [0, 0] } else { [1 << 40, 1 << 40] };
        let spec = VaultsSpec::new(
            address(&format!("empty rate pool {n}")),
            busy,
            mint(5_700 + n),
            reserves,
        );
        spec.put(&mut chain);
        keys.extend(keys_of(&spec));
        specs.push(spec);
    }
    timed(&mut w, &mut f, &mut chain, &keys, 10);
    timed(&mut w, &mut f, &mut chain, &[], 11);
    timed(&mut w, &mut f, &mut chain, &[], 12);
    let ib = index.mint(&busy).unwrap();
    assert!(index.rates(ib).is_some(), "a busy mint's rates");
    let before = index.rates_work();
    for slot in 13..=20 {
        timed(&mut w, &mut f, &mut chain, &[], slot);
    }
    let quiet = index.rates_work();
    assert_eq!(
        quiet.pools - before.pools,
        0,
        "slots with no write: {quiet:?} from {before:?}"
    );
    let s = specs[0].state;
    let vault = token_account(&s.quote, &specs[0].key, 1 << 30, &TOKEN_PROGRAM);
    chain.put(s.quote_vault, vault);
    feed(&mut w, &mut f, &chain, &[s.quote_vault], 21);
    timed(&mut w, &mut f, &mut chain, &[], 22);
    let moved = index.rates_work();
    assert_eq!(
        moved.pools - quiet.pools,
        1,
        "its write: {moved:?} from {quiet:?}"
    );
}

/// **A pool missing a mint of its own is read again for the rates when
/// the mint comes, not at every slot**: a busy mint's pool of a coin of
/// Token-2022 whose mint is not held pays nothing; slots with no write
/// read none of its pools again, and the mint written makes the pool
/// pay what it pays at the next slot's rates.
///
/// Red before: the pool missing its mint was read again at each of the
/// eight slots, as a pool with no state is. A router whose node reads
/// it no mint for many pools (their asks let go past the index's bound)
/// read them all again at every slot.
#[test]
fn a_pool_missing_its_mint_is_read_again_when_the_mint_comes_not_each_slot() {
    use dad_token::address::TOKEN_2022_PROGRAM;
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let busy = mint(9_300);
    let mut chain = Chain::new();
    let mut keys = Vec::new();
    for n in 0..=dad_search::market::BUSY {
        let spec = VaultsSpec::new(
            address(&format!("mint rate pool {n}")),
            busy,
            mint(5_900 + n),
            [1 << 40, 1 << 40],
        );
        spec.put(&mut chain);
        keys.extend(keys_of(&spec));
    }
    let missing = mint(8_101);
    let spec = VaultsSpec::new(
        address("mint rate pool missing"),
        busy,
        missing,
        [1 << 40, 1 << 40],
    )
    .programs(TOKEN_PROGRAM, TOKEN_2022_PROGRAM);
    spec.put(&mut chain);
    keys.extend(keys_of(&spec));
    chain.forget(&missing);
    timed(&mut w, &mut f, &mut chain, &keys, 10);
    timed(&mut w, &mut f, &mut chain, &[], 11);
    timed(&mut w, &mut f, &mut chain, &[], 12);
    let ib = index.mint(&busy).unwrap();
    let amount = 1_000_000;
    let paid = |index: &Index| {
        let rates = index.rates(ib).expect("a busy mint's rates");
        let id = index.mint(&missing).unwrap();
        let at = rates.ids.binary_search(&id).expect("a neighbour's rate");
        rates.rates[at].leg_bound(true, amount)
    };
    assert!(paid(&index) < 16, "missing its mint, it pays nothing");
    let before = index.rates_work();
    for slot in 13..=20 {
        timed(&mut w, &mut f, &mut chain, &[], slot);
    }
    let quiet = index.rates_work();
    assert_eq!(
        quiet.pools - before.pools,
        0,
        "slots with no write: {quiet:?} from {before:?}"
    );
    spec.put(&mut chain);
    timed(&mut w, &mut f, &mut chain, &[missing], 21);
    timed(&mut w, &mut f, &mut chain, &[], 22);
    assert!(paid(&index) > amount / 2, "its mint held, it pays");
    let came = index.rates_work();
    assert_eq!(
        came.pools - quiet.pools,
        1,
        "its mint written: {came:?} from {quiet:?}"
    );
}

/// **What is paid into a vault many pools share holds up no rate**: the
/// quote mint of one pool stops withholding a tenth at slot 45, while the
/// vault 1,280 pools of the same busy mint pay into is paid at every slot;
/// the pool's rate is the new one in that slot.
///
/// Red (a balance taken for a move): the vault's pools wait in the line
/// each slot, 64 at a time, and the rate with them.
#[test]
fn what_is_paid_into_a_shared_vault_holds_up_no_rate() {
    let (busy, taxed, quote) = (mint(9_300), mint(6_000), mint(6_001));
    let fee = |bps: u16| Mint::token_2022(6).with_fee(bps, u64::MAX).account();
    let settings = IndexSettings {
        rates: true,
        ..IndexSettings::default()
    };
    let (store, index, _, _) = parts_of(64 << 20, 1 << 20, 4, &settings);
    let mut chain = Chain::new();
    chain.put(taxed, fee(1_000));
    let mut keys = Vec::new();
    let own = VaultsSpec::new(address("taxed pool"), busy, taxed, [1 << 40, 1 << 40])
        .programs(TOKEN_PROGRAM, TOKEN_2022_PROGRAM);
    own.put(&mut chain);
    keys.extend(keys_of(&own));
    let curve = |n: usize| {
        let key = address(&format!("curve {n}"));
        VaultsSpec::new(key, busy, quote, [1 << 40, 1 << 40])
    };
    let first = curve(0);
    let (a, b) = (first.state.base_vault, first.state.quote_vault);
    let mut last = first;
    for n in 0..1_280 {
        last = curve(n).vaults(a, b).shared(true).paid(true);
        last.put(&mut chain);
        keys.extend(keys_of(&last));
    }
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let rate = |index: &Index| {
        let rates = index.rates(index.mint(&busy).unwrap()).expect("its rates");
        let other = index.mint(&taxed).unwrap();
        let of = |r: &&dad_search::market::Rate| r.other == other;
        rates.rates.iter().find(of).unwrap().out[0].rate
    };
    timed(&mut w, &mut f, &mut chain, &keys, 10);
    timed(&mut w, &mut f, &mut chain, &keys, 11);
    for slot in 12..40 {
        timed(&mut w, &mut f, &mut chain, &[], slot);
    }
    let tenth = rate(&index);
    let mut reached = None;
    for slot in 40..=70u64 {
        let reserves = [(1 << 40) + slot, 1 << 40];
        VaultsSpec { reserves, ..last }.put(&mut chain);
        let mut wrote = vec![a];
        if slot == 45 {
            chain.put(taxed, fee(0));
            wrote.push(taxed);
        }
        timed(&mut w, &mut f, &mut chain, &wrote, slot);
        if reached.is_none() && rate(&index) > tenth {
            reached = Some(slot);
        }
    }
    assert_eq!(reached, Some(45), "the slot the new rate is of");
}
