//! **A coin's pools are found from the coin.**
//!
//! A launch curve's account does not name its coin: the index keeps no
//! table of curves and coins, and finds a coin's curve by deriving its
//! address when a request names the coin ([`Index::look`]). These tests
//! hold, on made-up pools of the kit's venues:
//!
//! - a coin whose curve the index never opened is quoted with no read, and
//!   once the store forgot the curve, after one round of reads;
//! - a store at its limit admits the next curve, and a memo of derived
//!   coins at its bound still answers: the newest coin is quoted the first
//!   time it is asked for;
//! - two requests that opened one pool install one state;
//! - "no route" is said only once every pool a coin derives was looked at,
//!   and "being read" before;
//! - a route of three steps from a hub through a coin no request named is
//!   found by deriving one step further, with no scan;
//! - the guarded mints, those of most pools first.

#![forbid(unsafe_code)]

use std::sync::Arc;

use dad_budget::{Bound, Ledger, Limit, PartSpec, GIB};
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings, Look, DERIVED};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder, Writer, SWEEP_ROWS};
use dad_search::guard::Limits;
use dad_search::market::{Edges, Looked, Market, Pinned};
use dad_search::route::{self, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};
use dad_store::{Got, Origin, Store};
use dad_testkit::accounts::{account, address, Chain, Mint};
use dad_testkit::curve::{curve_of, CurveSpec};
use dad_testkit::vaults::{canonical, VaultsSpec};
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{CLOCK_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{Account, Address, Mode, Registry, Venue};

/// The owner of the sysvars.
const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
/// A hub beside wrapped SOL.
const USD: Address = address("derive usd");

fn registry() -> Arc<Registry> {
    Arc::new(
        Registry::new([
            &KIT_CURVE as &'static dyn Venue,
            &KIT_VAULTS as &'static dyn Venue,
            &KIT_WALK as &'static dyn Venue,
        ])
        .unwrap(),
    )
}

fn coin(n: u32) -> Address {
    address(&format!("derive coin {n:05}"))
}

/// The hubs: wrapped SOL, then a dollar.
fn settings() -> IndexSettings {
    IndexSettings {
        hubs: vec![WRAPPED_SOL_MINT, USD],
        ..IndexSettings::default()
    }
}

/// A store and an index of the kit's venues on one ledger: the state
/// tier bounded at `state` bytes and the derived memo at `derived` where
/// they are given.
fn parts(state: Option<u64>, derived: Option<u64>) -> (Arc<Store>, Arc<Index>, Arc<Ledger>) {
    let mut specs = dad_store::PARTS.to_vec();
    for spec in dad_index::PARTS {
        specs.push(match (spec.name == DERIVED.name, derived) {
            (true, Some(max)) => PartSpec {
                bound: Bound::Share {
                    bps: 50,
                    max: Some(max),
                },
                ..spec
            },
            _ => spec,
        });
    }
    let limit = state.map(|state| {
        let budget = Limit::from_bytes(GIB).unwrap().budget();
        let memos: u64 = specs
            .iter()
            .filter_map(|p| match p.bound {
                Bound::Share { bps, max } => {
                    let share = budget * u64::from(bps) / 10_000;
                    Some(max.map_or(share, |max| share.min(max)))
                }
                // A fixed part's bytes are not the state tier's either.
                Bound::Bytes(bytes) => Some(bytes),
                _ => None,
            })
            .sum();
        specs.push(PartSpec {
            name: "test.filler",
            tier: dad_budget::Tier::Fixed,
            bound: Bound::Bytes(budget - state - memos),
        });
        Limit::from_bytes(GIB).unwrap()
    });
    let ledger = Arc::new(Ledger::new(limit, &specs).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 4));
    let index = Index::new(registry(), store.clone(), ledger.clone(), dir, &settings());
    (store, index, ledger)
}

/// The `Clock` sysvar at `slot`.
fn clock(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    account(SYSVAR, bytes, 1)
}

/// Puts `keys` of `chain` at `slot` as `origin` brings them, as the loop
/// does: one the chain has not, as its absence.
fn put(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    chain: &Chain,
    keys: &[Address],
    slot: u64,
    origin: Origin,
) {
    for key in keys {
        let (owner, lamports, data) = match dad_venue::Accounts::get(chain, key) {
            dad_venue::Held::Present(a) => (a.owner, a.lamports, a.data),
            _ => (Address::default(), 0, Vec::new().into()),
        };
        let write = AccountWrite {
            key: *key,
            owner,
            lamports,
            data,
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        let role = f.role(&write);
        let put = w.put(write.clone(), role, origin);
        f.written(w, &put, &write);
    }
}

/// A boundary at `slot`, the clock written at it.
fn boundary(w: &mut Writer<'_>, f: &mut IndexFollower, slot: u64) {
    let mut sysvars = Chain::new();
    sysvars.put(CLOCK_SYSVAR, clock(slot));
    put(w, f, &sysvars, &[CLOCK_SYSVAR], slot, Origin::Feed);
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    f.boundary(w);
}

/// The feed writes `keys` of `chain` at `slot`, then a boundary.
fn feed(w: &mut Writer<'_>, f: &mut IndexFollower, chain: &Chain, keys: &[Address], slot: u64) {
    put(w, f, chain, keys, slot, Origin::Feed);
    boundary(w, f, slot);
}

/// What a request's look hands the writer, applied as the loop applies
/// it, and the boundary the loop tells after it.
fn post(w: &mut Writer<'_>, f: &mut IndexFollower, index: &Arc<Index>, look: &mut Look, slot: u64) {
    if let Some(work) = look.work(index) {
        work(w, f);
    }
    boundary(w, f, slot);
}

/// A read of `keys` from the chain at `slot`, as the loop applies one.
fn read(w: &mut Writer<'_>, f: &mut IndexFollower, chain: &Chain, keys: &[Address], slot: u64) {
    put(w, f, chain, keys, slot, Origin::Read);
    boundary(w, f, slot);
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

/// An exact-in quote of `amount` of `input` for `output`, in at most
/// three steps.
#[expect(clippy::result_large_err, reason = "the search's own answer")]
fn quote(index: &Index, input: Address, output: Address, amount: u64) -> Result<Answer, NoAnswer> {
    quote_in(index, input, output, amount, 3)
}

/// The same, in at most `steps` steps.
#[expect(clippy::result_large_err, reason = "the search's own answer")]
fn quote_in(
    index: &Index,
    input: Address,
    output: Address,
    amount: u64,
    steps: u8,
) -> Result<Answer, NoAnswer> {
    let ask = Ask {
        input,
        output,
        amount,
        mode: Mode::ExactIn,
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
    };
    route::quote(index, &Builds, &ask, None, &mut Scratch::new())
}

fn pools(answer: &Answer) -> Vec<Address> {
    answer.routes[0].steps.iter().map(|s| s.pool).collect()
}

/// The pool of the two hubs and their mints, in the order the feed is to
/// write them: the pool first, which wants the mints, so that a route can
/// move them.
fn hubs(chain: &mut Chain) -> Vec<Address> {
    chain
        .put(WRAPPED_SOL_MINT, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account());
    let spec = VaultsSpec::new(
        address("derive hub pool"),
        WRAPPED_SOL_MINT,
        USD,
        [1 << 40, 1 << 40],
    );
    spec.put(chain);
    vec![
        spec.key,
        spec.state.base_vault,
        spec.state.quote_vault,
        WRAPPED_SOL_MINT,
        USD,
    ]
}

/// A pool of `coin` against the dollar, its accounts put on `chain`: the
/// feed's write of it makes the index want the coin's mint, which is then
/// held.
fn dollar_pool(chain: &mut Chain, coin: Address) -> Vec<Address> {
    let spec = VaultsSpec::new(
        address(&format!("dollar pool of {coin}")),
        coin,
        USD,
        [1 << 30, 1 << 30],
    );
    spec.put(chain);
    vec![
        spec.key,
        spec.state.base_vault,
        spec.state.quote_vault,
        coin,
    ]
}

/// **A coin whose curve the index never opened is quoted with no read**:
/// its curve's account is in the store as the feed left it, and its mint,
/// which a pool of the coin on another venue wanted; nothing named the
/// coin to the curve. A request derives the curve, opens it from the store,
/// and the writer installs it. **Once the store forgot a curve and its
/// coin's mint, one round of reads** brings them back: the look asks for
/// both at once.
///
/// Red: the look asked for the held curve to be read instead of opening it
/// (no quote with no read); the look left out the coin's mint where its
/// curve is not held (a second round needed).
#[test]
fn a_coin_never_opened_is_quoted_with_no_read_and_after_forgetting_with_one_round() {
    let (store, index, ledger) = parts(Some(96 * 1_024), None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let (x, v) = (coin(1), coin(6));
    let mut chain = Chain::new();
    let mut keys = hubs(&mut chain);
    let curve = CurveSpec::new(x).put(&mut chain);
    keys.push(curve);
    keys.extend(dollar_pool(&mut chain, x));
    // The pool of the hubs is written at every slot: the hubs' mints are
    // shared with it, and never the least fresh.
    let hub_keys = keys[..3].to_vec();
    feed(&mut w, &mut f, &chain, &keys, 10);
    assert!(
        matches!(store.get(&x), Got::Present(..)),
        "its mint is held"
    );

    // Never opened: nothing names its coin to the curve. The coin is
    // reached through the dollar, and not in one step.
    assert!(quote_in(&index, WRAPPED_SOL_MINT, x, 1_000_000_000, 1).is_err());
    assert_eq!(index.looked(&x), Looked::Unknown);
    let mut look = Look::new();
    index.look(&[WRAPPED_SOL_MINT, x], &mut look);
    assert_eq!(look.looked(&WRAPPED_SOL_MINT), Looked::Complete, "a hub");
    assert_eq!(
        look.derivations(),
        3,
        "one derivation a venue, for the coin alone"
    );
    assert_eq!(look.opened(), 1, "the curve, opened from the store");
    // The canonical pool of the coin is not held: to be read, behind.
    let successor = canonical(&x, &WRAPPED_SOL_MINT).unwrap();
    assert_eq!(look.fetch(), &[successor][..]);
    post(&mut w, &mut f, &index, &mut look, 11);
    let answer =
        quote_in(&index, WRAPPED_SOL_MINT, x, 1_000_000_000, 1).expect("quoted with no read");
    assert_eq!(pools(&answer), vec![curve]);
    assert_eq!(
        index.looked(&x),
        Looked::Fetching,
        "a pool it derives is being read"
    );

    // A coin of no other pool: its curve opened once its mint was read.
    let v_curve = CurveSpec::new(v).put(&mut chain);
    feed(&mut w, &mut f, &chain, &[v_curve], 12);
    index.look(&[v], &mut look);
    assert!(look.fetch().contains(&v), "its mint, at first open");
    let asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 13);
    read(&mut w, &mut f, &chain, &asked, 14);
    assert_eq!(
        pools(&quote(&index, WRAPPED_SOL_MINT, v, 1_000_000_000).unwrap()),
        vec![v_curve]
    );

    // The store at its limit forgets that curve and its coin's mint, the
    // least fresh, as other curves come.
    let mut n = 0;
    while !matches!(store.get(&v_curve), Got::NotHeld) {
        n += 1;
        assert!(n < 5_000, "the store never forgot the curve");
        let other = CurveSpec::new(coin(1_000 + n));
        let key = other.put(&mut chain);
        let slot = 20 + u64::from(n);
        put(&mut w, &mut f, &chain, &[key], slot, Origin::Feed);
        put(&mut w, &mut f, &chain, &hub_keys, slot, Origin::Feed);
        let s = store.clone();
        w.sweep(SWEEP_ROWS, &mut |victim| f.forget(&s, victim));
        boundary(&mut w, &mut f, slot);
    }
    assert!(ledger.report().part("store.rows").unwrap().evicted > 0);
    assert!(
        matches!(store.get(&v), Got::NotHeld),
        "its mint went with it"
    );
    let head = 20 + u64::from(n);
    assert!(quote(&index, WRAPPED_SOL_MINT, v, 1_000_000_000).is_err());
    assert_ne!(index.looked(&v), Looked::Complete, "its curve is not held");

    // One round: what the look asks for, read once.
    index.look(&[WRAPPED_SOL_MINT, v], &mut look);
    assert_eq!(look.derivations(), 0, "the memo holds the coin");
    assert!(look.fetch().contains(&v_curve) && look.fetch().contains(&v));
    let asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, head + 1);
    read(&mut w, &mut f, &chain, &asked, head + 2);
    let answer = quote(&index, WRAPPED_SOL_MINT, v, 1_000_000_000).expect("quoted after one round");
    assert_eq!(pools(&answer), vec![v_curve]);
    index.look(&[WRAPPED_SOL_MINT, v], &mut look);
    assert!(look.fetch().is_empty(), "nothing of it left to read");
    assert_eq!(look.looked(&v), Looked::Complete);
}

/// **A store at its limit admits the next
/// curve, and its coin is quoted the first time it is asked for; the memo
/// of derived coins at its bound still answers.** The store is filled with
/// curves to its limit, the memo with coins to its bound. The next curve
/// the feed brings is quoted on its coin's first request with no read; a
/// coin whose curve comes only after its request, read once, is opened
/// from the memo when it comes; and a coin the memo forgot is derived
/// again, and answered.
///
/// Red: the memo refusing a coin at its bound (the coin whose curve comes
/// after its request is never opened).
#[test]
fn a_store_at_its_limit_and_the_memo_at_its_bound_still_quote_the_newest_coin() {
    let coins_in_memo = 40u64;
    let (store, index, ledger) = parts(
        Some(256 * 1_024),
        Some(coins_in_memo * (dad_index::COIN_BYTES + 2 * dad_index::CAND_BYTES)),
    );
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let keys = hubs(&mut chain);
    let hub_keys = keys[..3].to_vec();
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    let mut slot = 10;
    // The memo past its bound: twice as many coins as it holds looked at,
    // each with no pool.
    for n in 0..2 * coins_in_memo as u32 {
        slot += 1;
        index.look(&[coin(n)], &mut look);
        post(&mut w, &mut f, &index, &mut look, slot);
    }
    // The store at its limit: curves the feed brings, nobody asked for.
    let mut n = 0u32;
    while ledger.report().part("store.rows").unwrap().evicted == 0 {
        n += 1;
        assert!(n < 10_000, "the store never reached its limit");
        slot += 1;
        let key = CurveSpec::new(coin(10_000 + n)).put(&mut chain);
        put(&mut w, &mut f, &chain, &[key], slot, Origin::Feed);
        put(&mut w, &mut f, &chain, &hub_keys, slot, Origin::Feed);
        let s = store.clone();
        w.sweep(SWEEP_ROWS, &mut |victim| f.forget(&s, victim));
        boundary(&mut w, &mut f, slot);
    }

    // The next curve is admitted, and its coin quoted the first time.
    let next = coin(20_000);
    slot += 1;
    let curve = CurveSpec::new(next).put(&mut chain);
    let mut written = vec![curve];
    written.extend(dollar_pool(&mut chain, next));
    written.extend(&hub_keys);
    put(&mut w, &mut f, &chain, &written, slot, Origin::Feed);
    let s = store.clone();
    w.sweep(SWEEP_ROWS, &mut |victim| f.forget(&s, victim));
    boundary(&mut w, &mut f, slot);
    assert!(matches!(store.get(&curve), Got::Present(..)), "admitted");
    index.look(&[next], &mut look);
    assert_eq!(look.opened(), 1);
    slot += 1;
    post(&mut w, &mut f, &index, &mut look, slot);
    let answer =
        quote_in(&index, WRAPPED_SOL_MINT, next, 1_000_000_000, 1).expect("quoted, no read");
    assert_eq!(pools(&answer), vec![curve]);

    // A coin asked for before its curve is held: read once, opened from
    // what the memo says of its curve when it comes.
    let later = coin(30_000);
    let late_curve = curve_of(&later).unwrap();
    index.look(&[later], &mut look);
    assert!(look.fetch().contains(&late_curve));
    slot += 1;
    post(&mut w, &mut f, &index, &mut look, slot);
    CurveSpec::new(later).put(&mut chain);
    slot += 1;
    read(&mut w, &mut f, &chain, &[late_curve, later], slot);
    let answer = quote(&index, WRAPPED_SOL_MINT, later, 1_000_000_000)
        .expect("opened from the memo when its curve came");
    assert_eq!(pools(&answer), vec![late_curve]);
    let memo = ledger.report().part(DERIVED.name).copied().unwrap();
    assert!(
        memo.evicted > 0 && memo.bytes <= memo.bound && memo.refused == 0,
        "{memo:?}"
    );

    // A coin the memo forgot is derived again, and answered.
    index.look(&[coin(0)], &mut look);
    assert_eq!(look.derivations(), 3, "forgotten: derived again");
    assert_eq!(look.looked(&coin(0)), Looked::Fetching);
}

/// **Where a coin's pools are not is let go with the coin.** A request names
/// a coin of no pool: what it derives is read, and held absent. While the
/// memo holds the coin, a look at it reads nothing. Enough other coins come
/// for the memo to let it go: the rows of its pools leave the store, every
/// one, their places free and counted as room; those of a coin the memo holds
/// stay, and so does the absence an account of an open pool is. The coin named
/// again is read again, as many accounts as the first time, in one round.
///
/// Red (the memo's coins let go alone): the rows stay until the store is at
/// its bound.
#[test]
fn where_a_coins_pools_are_not_is_let_go_with_the_coin() {
    let coins_in_memo = 20u64;
    let (store, index, _) = parts(
        None,
        Some(coins_in_memo * (dad_index::COIN_BYTES + 2 * dad_index::CAND_BYTES)),
    );
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let keys = hubs(&mut chain);
    feed(&mut w, &mut f, &chain, &keys, 10);
    // An account an open pool reads, not on chain.
    let of_a_pool = coin(90_000);
    w.want(of_a_pool, dad_store::UnitId(0), dad_store::Class::Own);
    w.absent(&of_a_pool, 10);

    let (mut look, mut slot) = (Look::new(), 10);
    let mut ask = |w: &mut Writer<'_>, f: &mut IndexFollower, n: u32| -> Vec<Address> {
        slot += 32;
        index.look(&[coin(n)], &mut look);
        let fetch = look.fetch().to_vec();
        post(w, f, &index, &mut look, slot);
        slot += 1;
        read(w, f, &chain, &fetch, slot);
        fetch
    };
    let absent = |keys: &[Address]| {
        let held = |k: &&Address| matches!(store.get(k), Got::Absent(_));
        keys.iter().filter(held).count()
    };
    let first = ask(&mut w, &mut f, 0);
    assert!(!first.is_empty());
    assert_eq!(absent(&first), first.len());
    assert!(ask(&mut w, &mut f, 0).is_empty(), "known: nothing read");

    let mut last = Vec::new();
    for n in 1..=2 * coins_in_memo as u32 {
        last = ask(&mut w, &mut f, n);
    }
    assert_eq!(absent(&first), 0, "let go with the coin");
    assert!(first.iter().all(|k| store.get(k) == Got::NotHeld));
    assert_eq!(absent(&last), last.len(), "the memo holds this coin");
    assert!(matches!(store.get(&of_a_pool), Got::Absent(10)));
    assert!(store.free_places() > 0);

    let again = ask(&mut w, &mut f, 0);
    assert_eq!(again, first, "the same accounts, in one round");
    assert!(ask(&mut w, &mut f, 0).is_empty());
}

/// **Two requests that opened one pool install one state.** Both look at
/// the coin before either hands over what it found, both open its curve;
/// the first hand installs it, the second changes nothing: one pool in
/// the coin's list, its state not replaced, counted once, and both
/// requests answered.
///
/// Red: the writer installing every hand (the second replaces the
/// state).
#[test]
fn two_requests_opening_one_pool_install_one_state() {
    let (store, index, ledger) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let x = coin(2);
    let mut chain = Chain::new();
    let mut keys = hubs(&mut chain);
    let curve = CurveSpec::new(x).put(&mut chain);
    keys.push(curve);
    keys.extend(dollar_pool(&mut chain, x));
    feed(&mut w, &mut f, &chain, &keys, 10);
    let (mut one, mut two) = (Look::new(), Look::new());
    index.look(&[WRAPPED_SOL_MINT, x], &mut one);
    index.look(&[WRAPPED_SOL_MINT, x], &mut two);
    assert_eq!((one.opened(), two.opened()), (1, 1));
    post(&mut w, &mut f, &index, &mut one, 11);
    let id = index.mint(&x).unwrap();
    let wsol = index.mint(&WRAPPED_SOL_MINT).unwrap();
    let mut edges = Edges::new();
    assert_eq!(index.pair(id, wsol, &mut edges), 1);
    let first = index.pool(edges[0].pool).unwrap();
    let held = first.held().pool as *const dyn dad_venue::Pool as *const u8;
    let states = ledger.report().part("index.states").unwrap().entries;
    post(&mut w, &mut f, &index, &mut two, 12);
    assert_eq!(index.pair(id, wsol, &mut edges), 1, "one pool");
    let again = index.pool(edges[0].pool).unwrap();
    assert_eq!(
        again.held().pool as *const dyn dad_venue::Pool as *const u8,
        held,
        "the state installed first is the one held"
    );
    assert_eq!(
        ledger.report().part("index.states").unwrap().entries,
        states
    );
    for _ in 0..2 {
        let answer = quote(&index, WRAPPED_SOL_MINT, x, 1_000_000_000).unwrap();
        assert_eq!(pools(&answer), vec![curve]);
    }
}

/// **An account of another program at an address a coin derives is no
/// pool, and the coin is looked at in full**: anyone can send lamports
/// there. The writer's word and the look's are the same; a curve made at
/// that address later is quoted.
///
/// Red: the writer counting such an address as still to be read (the coin
/// being looked for, for good, its accounts read again at every look).
#[test]
fn lamports_sent_to_a_derived_address_leave_the_coin_looked_at_in_full() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let y = coin(3);
    let mut chain = Chain::new();
    let keys = hubs(&mut chain);
    chain.put(y, Mint::spl(6).account());
    let curve = curve_of(&y).unwrap();
    let system = Address::new_from_array([0; 32]);
    chain.put(curve, account(system, Vec::new(), 1));
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[WRAPPED_SOL_MINT, y], &mut look);
    let asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 11);
    read(&mut w, &mut f, &chain, &asked, 12);
    assert!(matches!(store.get(&curve), Got::Present(..)));
    index.look(&[WRAPPED_SOL_MINT, y], &mut look);
    assert_eq!(look.looked(&y), Looked::Complete);
    post(&mut w, &mut f, &index, &mut look, 13);
    assert_eq!(index.looked(&y), Looked::Complete);

    assert_eq!(CurveSpec::new(y).put(&mut chain), curve);
    feed(&mut w, &mut f, &chain, &[curve], 14);
    let answer = quote(&index, WRAPPED_SOL_MINT, y, 1_000_000_000).expect("the curve's quote");
    assert_eq!(pools(&answer), vec![curve]);
}

/// **"No route" only once every pool a coin derives was looked at**, and
/// the answer tells "being read" from "no such pool": a coin of no pool
/// is being read until the reads of its derived pools say they are not on
/// chain, then there is no route.
///
/// Red: the writer counting a pool not held as looked at (no route said
/// before the reads).
#[test]
fn no_route_is_said_only_once_every_derived_pool_was_looked_at() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let y = coin(3);
    let mut chain = Chain::new();
    let keys = hubs(&mut chain);
    chain.put(y, Mint::spl(6).account());
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[WRAPPED_SOL_MINT, y], &mut look);
    assert_eq!(look.looked(&y), Looked::Fetching);
    let asked = look.fetch().to_vec();
    assert!(asked.contains(&curve_of(&y).unwrap()) && asked.contains(&y));
    post(&mut w, &mut f, &index, &mut look, 11);
    assert_eq!(index.looked(&y), Looked::Fetching);
    assert!(matches!(
        quote(&index, WRAPPED_SOL_MINT, y, 1_000),
        Err(NoAnswer::Fetching(_))
    ));
    // Read: none of its pools is on chain.
    read(&mut w, &mut f, &chain, &asked, 12);
    assert_eq!(index.looked(&y), Looked::Complete);
    assert!(matches!(
        quote(&index, WRAPPED_SOL_MINT, y, 1_000),
        Err(NoAnswer::NoRoute)
    ));
}

/// **Three steps from a hub through a coin no request named,
/// found by deriving one step further.** A coin's one pool is against
/// another coin whose only market is its curve, which nothing opened. A
/// request from the dollar to the first coin derives the second, the coin
/// of a pool of the first, and the route is the dollar to wrapped SOL, the
/// curve, the pool: the derivations and the pool quotes counted.
///
/// Red: no derivation one step further (no route).
#[test]
fn three_steps_from_a_hub_through_a_coin_found_one_step_further() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let (z, y) = (coin(4), coin(5));
    let mut chain = Chain::new();
    let mut keys = hubs(&mut chain);
    let hub_pool = keys[0];
    let pool = VaultsSpec::new(address("derive coin pool"), z, y, [1 << 50, 1 << 50]);
    pool.put(&mut chain);
    keys.extend([
        pool.key,
        pool.state.base_vault,
        pool.state.quote_vault,
        pool.state.base,
        pool.state.quote,
    ]);
    let curve = CurveSpec::new(y).put(&mut chain);
    keys.push(curve);
    feed(&mut w, &mut f, &chain, &keys, 10);
    assert!(quote(&index, USD, z, 1_000_000).is_err());

    let mut look = Look::new();
    index.look(&[USD, z], &mut look);
    // The coin one step further: its curve opened, its canonical pool
    // being read.
    assert_eq!(look.looked(&y), Looked::Fetching);
    assert_eq!(look.derivations(), 6, "three venues for each of two coins");
    assert_eq!(look.opened(), 1);
    // The pools the first coin derives are read behind; the route does
    // not wait for them.
    post(&mut w, &mut f, &index, &mut look, 11);
    let answer = quote(&index, USD, z, 1_000_000).expect("three steps");
    assert_eq!(pools(&answer), vec![hub_pool, curve, pool.key]);
    assert_eq!(answer.spent.quotes, 6, "{:?}", answer.spent);
}

/// **The guarded mints**: under Token-2022, those with a transfer fee or
/// whose issuer can pause them; not a plain mint of either program. Those
/// of most pools first.
///
/// Red: a pausable mint left out.
#[test]
fn the_guarded_mints_are_those_whose_account_can_stop_or_tax_a_route() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let mut keys = hubs(&mut chain);
    let (taxed, paused, plain, plain22) = (coin(10), coin(11), coin(12), coin(13));
    chain
        .put(taxed, Mint::token_2022(6).with_fee(100, 1_000).account())
        .put(paused, Mint::token_2022(6).pausable(false).account())
        .put(plain22, Mint::token_2022(6).account());
    let mut n = 0;
    for (mint, pools) in [(taxed, 1), (paused, 2), (plain, 1), (plain22, 1)] {
        for _ in 0..pools {
            n += 1;
            let spec = VaultsSpec::new(
                address(&format!("guarded pool {n}")),
                mint,
                WRAPPED_SOL_MINT,
                [1_000, 1_000],
            )
            .programs(
                if mint == plain {
                    dad_token::address::TOKEN_PROGRAM
                } else {
                    dad_token::address::TOKEN_2022_PROGRAM
                },
                dad_token::address::TOKEN_PROGRAM,
            );
            spec.put(&mut chain);
            keys.extend([
                spec.key,
                spec.state.base_vault,
                spec.state.quote_vault,
                mint,
            ]);
        }
    }
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut guarded = Vec::new();
    index.guarded(&mut guarded);
    assert_eq!(guarded, vec![paused, taxed]);
}

/// **A coin a pool of which the store forgot is never "no route"**: its
/// one pool is one no derivation names, and every pool it derives was
/// read absent, so it is looked at in full and quoted; the store at its
/// limit forgets that pool. The coin is not looked at in full while the
/// pool is not published again ("being read", never "no route"), and is
/// quoted again once the pool is read.
///
/// Red: a coin looked at in full whatever the store forgot (no route).
#[test]
fn a_coin_whose_pool_the_store_forgot_is_never_no_route() {
    let (store, index, _) = parts(Some(96 * 1_024), None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let x = coin(7);
    let mut keys = hubs(&mut chain);
    let hub_keys = keys[..3].to_vec();
    let market = VaultsSpec::new(
        address("derive a pool no derivation names"),
        x,
        WRAPPED_SOL_MINT,
        [1_000_000_000_000_000, 1_000_000_000],
    )
    .fee(25);
    market.put(&mut chain);
    let market_keys = vec![
        market.key,
        market.state.base_vault,
        market.state.quote_vault,
        x,
    ];
    keys.extend(&market_keys);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[x, WRAPPED_SOL_MINT], &mut look);
    let asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 11);
    read(&mut w, &mut f, &chain, &asked, 12);
    assert_eq!(index.looked(&x), Looked::Complete);
    assert_eq!(
        pools(&quote_in(&index, WRAPPED_SOL_MINT, x, 1_000_000, 1).unwrap()),
        vec![market.key]
    );

    let mut n = 0u32;
    while !matches!(store.get(&market.key), Got::NotHeld) {
        n += 1;
        assert!(n < 5_000, "the store never forgot the pool");
        let key = CurveSpec::new(coin(40_000 + n)).put(&mut chain);
        let slot = 20 + u64::from(n);
        put(&mut w, &mut f, &chain, &[key], slot, Origin::Feed);
        put(&mut w, &mut f, &chain, &hub_keys, slot, Origin::Feed);
        let s = store.clone();
        w.sweep(SWEEP_ROWS, &mut |victim| f.forget(&s, victim));
        boundary(&mut w, &mut f, slot);
    }
    let head = 20 + u64::from(n);
    assert_ne!(
        index.looked(&x),
        Looked::Complete,
        "a pool of it only forgotten"
    );
    let answer = quote_in(&index, WRAPPED_SOL_MINT, x, 1_000_000, 1);
    assert!(matches!(answer, Err(NoAnswer::Fetching(_))), "{answer:?}");
    index.look(&[x, WRAPPED_SOL_MINT], &mut look);
    assert_ne!(look.looked(&x), Looked::Complete);

    // Read again: published, and the coin looked at in full again.
    read(&mut w, &mut f, &chain, &market_keys, head + 1);
    assert_eq!(index.looked(&x), Looked::Complete);
    assert_eq!(
        pools(&quote_in(&index, WRAPPED_SOL_MINT, x, 1_000_000, 1).unwrap()),
        vec![market.key]
    );
}

/// **A busy coin's derived pool, once published, is not opened again**:
/// the coin has more pools than a mint lists, so the index publishes no
/// list of its own; a second look finds its curve by the number the
/// memo keeps for it, opens nothing and hands the writer nothing.
///
/// Red: the curve found only in the coin's list (opened and handed over
/// at every look of a busy coin).
#[test]
fn a_busy_coins_derived_pool_is_not_opened_again() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let x = coin(8);
    let mut chain = Chain::new();
    let mut keys = hubs(&mut chain);
    keys.extend(dollar_pool(&mut chain, x));
    // More pools than a mint lists, each against a mint of its own: named
    // and listed before their mints are held.
    for n in 0..=dad_search::market::BUSY as u32 {
        let spec = VaultsSpec::new(
            address(&format!("derive busy pool {n}")),
            x,
            coin(50_000 + n),
            [1_000, 1_000],
        );
        spec.put(&mut chain);
        keys.push(spec.key);
    }
    let curve = CurveSpec::new(x).put(&mut chain);
    keys.push(curve);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let id = index.mint(&x).unwrap();
    assert_eq!(
        index.edges(id, &mut Edges::new()),
        0,
        "busy: no list of its own"
    );
    let mut look = Look::new();
    index.look(&[x], &mut look);
    assert_eq!(look.opened(), 1);
    post(&mut w, &mut f, &index, &mut look, 11);
    let asked = look.fetch().to_vec();
    read(&mut w, &mut f, &chain, &asked, 12);
    index.look(&[x], &mut look);
    assert_eq!(look.opened(), 0, "found by its number");
    assert!(look.work(&index).is_none());
    let answer = quote_in(&index, WRAPPED_SOL_MINT, x, 1_000_000_000, 1).unwrap();
    assert_eq!(pools(&answer), vec![curve]);
}

/// **A pool read absent behind a hole is not proof**: a coin's derived
/// pools are read not on chain while a hole's repair runs, at a slot below
/// the hole's end. The coin is "being read" until the repair is done; then
/// a look finds it looked at in full, hands the coin over, and there is
/// no route.
///
/// Red: an absence counted whatever the hole (no route said during the
/// repair).
#[test]
fn a_pool_read_absent_behind_a_hole_is_no_proof_until_the_repair() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let y = coin(9);
    let mut chain = Chain::new();
    let keys = hubs(&mut chain);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[WRAPPED_SOL_MINT, y], &mut look);
    let asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 11);
    // A hole from 12 to 20, its repair running; the reads at 15.
    w.gap(&dad_ingest::Gap {
        last: 11,
        resume: 20,
        cause: dad_ingest::GapCause::Detached,
    });
    read(&mut w, &mut f, &chain, &asked, 15);
    assert_eq!(index.looked(&y), Looked::Fetching, "behind the hole");
    assert!(matches!(
        quote(&index, WRAPPED_SOL_MINT, y, 1_000),
        Err(NoAnswer::Fetching(_))
    ));
    w.repaired(20);
    boundary(&mut w, &mut f, 21);
    index.look(&[WRAPPED_SOL_MINT, y], &mut look);
    assert_eq!(look.looked(&y), Looked::Complete);
    post(&mut w, &mut f, &index, &mut look, 22);
    assert_eq!(index.looked(&y), Looked::Complete);
    assert!(matches!(
        quote(&index, WRAPPED_SOL_MINT, y, 1_000),
        Err(NoAnswer::NoRoute)
    ));
}

/// **A coin whose only derived pool its module refuses is looked at in
/// full**: its curve's bytes do not price (a fee of the whole), every
/// other pool it derives is read not on chain: there is no route, not
/// "being read" for ever.
///
/// Red: a pool refused for its bytes never counted as looked at.
#[test]
fn a_coin_whose_derived_pool_is_refused_is_looked_at_in_full() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let z = coin(10);
    let mut chain = Chain::new();
    let mut keys = hubs(&mut chain);
    let refused = CurveSpec {
        coin: z,
        state: dad_testkit::curve::CurveState {
            fee_bps: 10_000,
            ..dad_testkit::curve::CurveState::LAUNCH
        },
    };
    keys.push(refused.put(&mut chain));
    keys.extend(dollar_pool(&mut chain, z));
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[WRAPPED_SOL_MINT, z], &mut look);
    assert_eq!(look.opened(), 0, "refused");
    let asked = look.fetch().to_vec();
    assert!(!asked.contains(&refused.key()));
    post(&mut w, &mut f, &index, &mut look, 11);
    read(&mut w, &mut f, &chain, &asked, 12);
    assert_eq!(index.looked(&z), Looked::Complete);
    assert!(quote_in(&index, WRAPPED_SOL_MINT, z, 1_000, 1).is_err());
}

/// **The accounts wanted in no unit are bounded, the least lately asked
/// let go**: a look of more coins than [`dad_index::ALONE`] accounts to
/// read, whose reads never come, leaves [`dad_index::ALONE`] wanted and
/// the store holding a row for each of those alone: the others were let
/// go, their rows with them. Read now, those still wanted are held; the
/// others are wanted again when asked again.
///
/// Red: the rows of the accounts let go kept by the store.
#[test]
fn the_accounts_wanted_in_no_unit_are_bounded_the_least_lately_asked_let_go() {
    let (store, index, ledger) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let keys = hubs(&mut chain);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let rows = |ledger: &Ledger| ledger.report().part("store.rows").unwrap().entries;
    let before = rows(&ledger);
    let coins: Vec<Address> = (0..1_400).map(|n| coin(70_000 + n)).collect();
    let mut look = Look::new();
    index.look(&coins, &mut look);
    let asked = look.fetch().to_vec();
    assert_eq!(asked.len(), 4_200);
    post(&mut w, &mut f, &index, &mut look, 11);
    let waiting = index.waiting();
    assert_eq!(
        (waiting.held, waiting.forgotten),
        (dad_index::ALONE as u64, 4_200 - dad_index::ALONE as u64)
    );
    assert_eq!(
        rows(&ledger),
        before + dad_index::ALONE as u64,
        "their rows let go"
    );
    read(&mut w, &mut f, &chain, &asked, 12);
    let held = asked
        .iter()
        .filter(|k| matches!(store.get(k), Got::Absent(_)))
        .count();
    assert_eq!(held, dad_index::ALONE, "the absences of those still wanted");
    assert_eq!(index.waiting().held, 0, "each written");
    // Asked again: the others wanted now, their absences held.
    index.look(&coins, &mut look);
    let again = look.fetch().to_vec();
    assert_eq!(again.len(), 4_200 - dad_index::ALONE);
    post(&mut w, &mut f, &index, &mut look, 13);
    read(&mut w, &mut f, &chain, &again, 14);
    assert!(again.iter().all(|k| matches!(store.get(k), Got::Absent(_))));
}

/// **Reads that never came do not stop a coin being quoted, nor "no
/// route" being said**: a look of more coins than
/// [`dad_index::ALONE`] accounts to read, whose reads never come; then a
/// coin whose curve is on chain and not held, and a coin of no pool, each
/// looked at and what the look asks read. The first is quoted through its
/// curve, the second has no route.
///
/// Red: the newest account asked not wanted once the bound is full (its
/// read not held: the coin is never quoted, the other never "no route").
#[test]
fn reads_that_never_came_do_not_stop_a_coin_being_quoted() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let keys = hubs(&mut chain);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let stuck: Vec<Address> = (0..1_400).map(|n| coin(80_000 + n)).collect();
    let mut look = Look::new();
    index.look(&stuck, &mut look);
    post(&mut w, &mut f, &index, &mut look, 11);
    let (y, z) = (coin(90_001), coin(90_002));
    chain
        .put(y, Mint::spl(6).account())
        .put(z, Mint::spl(6).account());
    let curve = CurveSpec::new(z).put(&mut chain);
    index.look(&[WRAPPED_SOL_MINT, y, z], &mut look);
    let asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 12);
    read(&mut w, &mut f, &chain, &asked, 13);
    let answer = quote_in(&index, WRAPPED_SOL_MINT, z, 1_000_000_000, 1);
    assert_eq!(answer.map(|a| pools(&a)).ok(), Some(vec![curve]), "quoted");
    assert!(matches!(
        quote_in(&index, WRAPPED_SOL_MINT, y, 1_000, 1),
        Err(NoAnswer::NoRoute)
    ));
}

/// **A pool the store forgot, read off chain since, is counted no more**:
/// the coin's one pool is forgotten by the store at its limit, then closed
/// on chain; a read of it (wanted by what reads it) holds its absence, and
/// the coin is looked at in full again: there is no route.
///
/// Red: a forgotten pool counted until it is published again, which a
/// closed pool never is (the coin "being read" for ever).
#[test]
fn a_pool_the_store_forgot_read_off_chain_is_counted_no_more() {
    let (store, index, _) = parts(Some(96 * 1_024), None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let x = coin(11);
    let mut keys = hubs(&mut chain);
    let hub_keys = keys[..3].to_vec();
    let market = VaultsSpec::new(
        address("derive a pool closed while forgotten"),
        x,
        WRAPPED_SOL_MINT,
        [1_000_000_000_000_000, 1_000_000_000],
    );
    market.put(&mut chain);
    keys.extend([
        market.key,
        market.state.base_vault,
        market.state.quote_vault,
        x,
    ]);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[x, WRAPPED_SOL_MINT], &mut look);
    let asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 11);
    read(&mut w, &mut f, &chain, &asked, 12);
    let mut n = 0u32;
    while !matches!(store.get(&market.key), Got::NotHeld) {
        n += 1;
        assert!(n < 5_000, "the store never forgot the pool");
        let key = CurveSpec::new(coin(95_000 + n)).put(&mut chain);
        let slot = 20 + u64::from(n);
        put(&mut w, &mut f, &chain, &[key], slot, Origin::Feed);
        put(&mut w, &mut f, &chain, &hub_keys, slot, Origin::Feed);
        let s = store.clone();
        w.sweep(SWEEP_ROWS, &mut |victim| f.forget(&s, victim));
        boundary(&mut w, &mut f, slot);
    }
    assert_ne!(index.looked(&x), Looked::Complete);
    // Closed on chain, then read.
    chain.gone(market.key);
    w.want(market.key, dad_store::UnitId::NONE, dad_store::Class::Own);
    let slot = 20 + u64::from(n) + 1;
    read(&mut w, &mut f, &chain, &[market.key], slot);
    assert!(matches!(store.get(&market.key), Got::Absent(_)));
    index.look(&[x, WRAPPED_SOL_MINT], &mut look);
    let asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, slot + 1);
    read(&mut w, &mut f, &chain, &asked, slot + 2);
    assert_eq!(index.looked(&x), Looked::Complete);
    assert!(matches!(
        quote_in(&index, WRAPPED_SOL_MINT, x, 1_000_000, 1),
        Err(NoAnswer::NoRoute)
    ));
}

/// **An account asked again is wanted as the newest**: a first lot of
/// 1,000 coins asks 3,000 accounts, none read; one of those coins, chosen
/// so that none of its accounts is among the first lot's four greatest
/// addresses, is asked again; a second lot of 1,364 coins asks 4,092 more,
/// so that 2,996 accounts must be let go. They are the first lot's but
/// that coin's (2,997 of them, the least lately asked): that coin's are
/// all kept, and every account of the second lot.
///
/// Red: an account asked again keeping its first age (that coin's
/// accounts let go with its lot, ties of an age being by address).
#[test]
fn an_account_asked_again_is_wanted_as_the_newest() {
    let (store, index, _) = parts(None, None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let keys = hubs(&mut chain);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    let mut ask = |w: &mut Writer<'_>, f: &mut IndexFollower, coins: &[Address], slot: u64| {
        index.look(coins, &mut look);
        let asked = look.fetch().to_vec();
        post(w, f, &index, &mut look, slot);
        asked
    };
    let first: Vec<Address> = (0..1_000).map(|n| coin(100_000 + n)).collect();
    let a1 = ask(&mut w, &mut f, &first, 11);
    assert_eq!(a1.len(), 3_000);
    let mut sorted = a1.clone();
    sorted.sort();
    let greatest = &sorted[sorted.len() - 4..];
    let again = *first
        .iter()
        .find(|c| {
            let mut one = Look::new();
            index.look(&[**c], &mut one);
            one.fetch().iter().all(|k| !greatest.contains(k))
        })
        .unwrap();
    let a3 = ask(&mut w, &mut f, &[again], 30);
    assert_eq!(a3.len(), 3);
    let second: Vec<Address> = (0..1_364).map(|n| coin(110_000 + n)).collect();
    let a4 = ask(&mut w, &mut f, &second, 40);
    assert_eq!(a4.len(), 4_092);
    let waiting = index.waiting();
    assert_eq!((waiting.held, waiting.forgotten), (4_096, 2_996));
    let all: Vec<Address> = a1.iter().chain(&a4).copied().collect();
    read(&mut w, &mut f, &chain, &all, 50);
    let held = |ks: &[Address]| {
        ks.iter()
            .filter(|k| matches!(store.get(k), Got::Absent(_)))
            .count()
    };
    let rest: Vec<Address> = a1.iter().filter(|k| !a3.contains(k)).copied().collect();
    assert_eq!(held(&a3), 3, "the accounts asked again, kept");
    assert_eq!(held(&a4), a4.len(), "the newest, kept");
    assert_eq!(held(&rest), 1, "the first lot let go but one");
}
