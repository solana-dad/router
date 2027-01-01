//! **A curve that completes.**
//!
//! When a pool its coin derives stops trading (a launch curve complete),
//! the index keeps the state it last priced on, asks for the pools the
//! coin derives in the same write, and says the pair migrates until it has
//! a market again: what a search measures a trade of the pair against,
//! and flags. These tests hold, on made-up pools of the kit's venues:
//!
//! - the state kept is the last that priced;
//! - the successor is asked for in the write that stops the curve, and
//!   routes the pair once read;
//! - a migration ends three ways, and not on a pool of the pair from
//!   before the stop;
//! - the kept state lost three ways (at its memo's bound, an index started
//!   with nothing after the stop, one started ten slots after it), the
//!   pair still migrates, and a route through another pool of the pair is
//!   declined as unmeasured.

#![forbid(unsafe_code)]

use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use dad_budget::{Bound, Ledger, Limit, PartSpec, GIB};
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings, Look, STOPPED};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder, Writer, SWEEP_ROWS};
use dad_search::guard::{Against, Declined, Limits};
use dad_search::market::{Looked, Market, Pinned};
use dad_search::route::{self, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};
use dad_store::{Got, Origin, Store};
use dad_testkit::accounts::{account, address, Chain, Mint};
use dad_testkit::curve::{CurveSpec, CurveState};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{CLOCK_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Decline, Info, Leg, LegReq, Mode, Moved, Named,
    Pair, Pool, Query, Refusal, Registry, Role, Row, Scan, Venue, Walk,
};

/// The owner of the sysvars.
const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
/// A hub beside wrapped SOL.
const USD: Address = address("migrate usd");
/// How long a pair migrates, here.
const SLOTS: u64 = 100;

/// The kit's venues, its pools of vaults those of `vaults`.
fn registry(vaults: &'static dyn Venue) -> Arc<Registry> {
    Arc::new(Registry::new([&KIT_CURVE as &'static dyn Venue, vaults, &KIT_WALK]).unwrap())
}

fn coin(n: u32) -> Address {
    address(&format!("migrate coin {n:05}"))
}

/// The hubs, wrapped SOL then a dollar, and a pair migrating
/// [`SLOTS`] slots at most.
fn settings() -> IndexSettings {
    IndexSettings {
        hubs: vec![WRAPPED_SOL_MINT, USD],
        stopped_slots: SLOTS,
        ..IndexSettings::default()
    }
}

/// A store and an index of the kit's venues on one ledger, the kept
/// states of pools that stopped bounded at `kept` bytes where it is given.
fn parts(kept: Option<u64>) -> (Arc<Store>, Arc<Index>, Arc<Ledger>) {
    parts_on(kept, registry(&KIT_VAULTS))
}

/// The same, the state tier bounded at `state` bytes.
fn parts_at(state: u64) -> (Arc<Store>, Arc<Index>, Arc<Ledger>) {
    let mut specs = dad_store::PARTS.to_vec();
    specs.extend(dad_index::PARTS);
    let budget = Limit::from_bytes(GIB).unwrap().budget();
    let memos: u64 = specs
        .iter()
        .filter_map(|p| match p.bound {
            Bound::Share { bps, .. } => Some(budget * u64::from(bps) / 10_000),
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
    let ledger = Arc::new(Ledger::new(Limit::from_bytes(GIB), &specs).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 4));
    let index = Index::new(
        registry(&KIT_VAULTS),
        store.clone(),
        ledger.clone(),
        dir,
        &settings(),
    );
    (store, index, ledger)
}

/// The same, of the venues of `registry`.
fn parts_on(kept: Option<u64>, registry: Arc<Registry>) -> (Arc<Store>, Arc<Index>, Arc<Ledger>) {
    let specs: Vec<PartSpec> = dad_store::PARTS
        .iter()
        .copied()
        .chain(
            dad_index::PARTS
                .iter()
                .map(|spec| match (spec.name == STOPPED.name, kept) {
                    (true, Some(max)) => PartSpec {
                        bound: Bound::Share {
                            bps: 25,
                            max: Some(max),
                        },
                        ..*spec
                    },
                    _ => *spec,
                }),
        )
        .collect();
    let ledger = Arc::new(Ledger::new(None, &specs).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 4));
    let index = Index::new(registry, store.clone(), ledger.clone(), dir, &settings());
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
        let (owner, lamports, data) = match Accounts::get(chain, key) {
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
/// `steps` steps.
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
/// write them: the pool first, which wants the mints.
fn hubs(chain: &mut Chain) -> Vec<Address> {
    chain
        .put(WRAPPED_SOL_MINT, Mint::spl(9).account())
        .put(USD, Mint::spl(6).account());
    let spec = VaultsSpec::new(
        address("migrate hub pool"),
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

/// What the curve of a coin goes through: trading, then moved by a buy,
/// then complete, its last token sold.
const TRADING: CurveState = CurveState {
    virtual_base: 1_000_000_000_000_000,
    virtual_quote: 35_000_000_000,
    real_base: 700_000_000_000_000,
    real_quote: 10_000_000_000,
    fee_bps: 100,
    complete: false,
};
const MOVED: CurveState = CurveState {
    virtual_base: 900_000_000_000_000,
    virtual_quote: 38_000_000_000,
    real_base: 600_000_000_000_000,
    real_quote: 13_000_000_000,
    ..TRADING
};
const COMPLETE: CurveState = CurveState {
    virtual_base: 200_000_000_000_000,
    virtual_quote: 175_000_000_000,
    real_base: 0,
    real_quote: 150_000_000_000,
    complete: true,
    ..TRADING
};

/// What a sale is, here: a million million atoms of the coin.
const SALE: u64 = 1_000_000_000_000;

/// **A coin and its pools**: its curve; a pool of it against wrapped SOL
/// from before the curve completes, at a far lower price and a fee of
/// five percent (under the guard's limit); the pool the coin derives
/// against wrapped SOL, its successor, not on chain yet.
struct Coin {
    coin: Address,
    curve: CurveSpec,
    other: VaultsSpec,
    successor: VaultsSpec,
}

impl Coin {
    fn new(n: u32) -> Coin {
        let coin = coin(n);
        Coin {
            coin,
            curve: CurveSpec {
                coin,
                state: TRADING,
            },
            other: VaultsSpec::new(
                address(&format!("migrate other pool {n}")),
                coin,
                WRAPPED_SOL_MINT,
                [1_000_000_000_000_000, 1_000_000_000],
            )
            .fee(500),
            successor: VaultsSpec::canonical(coin, [900_000_000_000_000, 38_000_000_000]),
        }
    }

    /// Its curve at `state`, put on `chain`: the curve's address.
    fn curve_at(&self, chain: &mut Chain, state: CurveState) -> Address {
        CurveSpec {
            state,
            ..self.curve
        }
        .put(chain)
    }

    /// The other pool's accounts and the coin's mint, as the feed writes
    /// them.
    fn other_keys(&self, chain: &mut Chain) -> Vec<Address> {
        self.other.put(chain);
        let s = &self.other.state;
        vec![self.other.key, s.base_vault, s.quote_vault, self.coin]
    }
}

/// **The pair of `c` up to its curve's stop**: the hubs, the other pool
/// and the curve trading at slot 10; a request's look opens the curve
/// (11); a buy moves it (12); the curve completes (13). The slot of the
/// stop.
fn to_the_stop(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    index: &Arc<Index>,
    chain: &mut Chain,
    c: &Coin,
) -> u64 {
    let mut keys = hubs(chain);
    keys.extend(c.other_keys(chain));
    keys.push(c.curve_at(chain, TRADING));
    feed(w, f, chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    assert_eq!(look.opened(), 1);
    post(w, f, index, &mut look, 11);
    let curve = c.curve_at(chain, MOVED);
    feed(w, f, chain, &[curve], 12);
    assert!(!index.migrating(index.mint(&c.coin).unwrap()));
    c.curve_at(chain, COMPLETE);
    feed(w, f, chain, &[curve], 13);
    13
}

/// A sale of the coin of `c` for wrapped SOL, in one step.
#[expect(clippy::result_large_err, reason = "the search's own answer")]
fn sale(index: &Index, c: &Coin) -> Result<Answer, NoAnswer> {
    quote_in(index, c.coin, WRAPPED_SOL_MINT, SALE, 1)
}

/// What the curve at `state` says a sale is worth at its spot price.
fn spot_of(c: &Coin, state: CurveState) -> u64 {
    let mut chain = Chain::new();
    let key = c.curve_at(&mut chain, state);
    chain.put(c.coin, Mint::spl(6).account());
    let pool = KIT_CURVE
        .open(&Candidate::of_mint(key, c.coin), &chain)
        .unwrap();
    pool.at_spot(&Query {
        accounts: &chain,
        clock: &dad_testkit::CLOCK,
        input: c.coin,
        amount: SALE,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
    .unwrap()
}

/// Whether `answer` is a decline for an impact nothing outside the route
/// measured.
fn unmeasured(answer: &Result<Answer, NoAnswer>) -> bool {
    matches!(answer, Err(NoAnswer::Declined(Declined::ImpactUnknown, _)))
}

/// **The state kept is the last that priced**: the curve's state after
/// the buy, not the one it was opened at and not the complete one; a
/// sale through the other pool is measured against it, and declined. The
/// pair migrates, flagged on the coin and not on wrapped SOL.
///
/// Red: the state kept being the one that stopped (no spot price on it).
#[test]
fn the_state_kept_is_the_last_that_priced() {
    let (store, index, _) = parts(None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(1);
    let stop = to_the_stop(&mut w, &mut f, &index, &mut chain, &c);
    let (x, sol) = (
        index.mint(&c.coin).unwrap(),
        index.mint(&WRAPPED_SOL_MINT).unwrap(),
    );
    assert!(index.migrating(x) && !index.migrating(sol));
    let kept = index.stopped(x, sol).expect("the state it last priced on");
    let held = kept.held();
    assert_eq!((held.key, held.state_slot), (c.curve.key(), stop - 1));
    let worth = held
        .pool
        .at_spot(&Query {
            accounts: held.accounts,
            clock: &dad_testkit::CLOCK,
            input: c.coin,
            amount: SALE,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .unwrap();
    assert_eq!(worth, spot_of(&c, MOVED));
    assert_ne!(worth, spot_of(&c, TRADING));
    match sale(&index, &c) {
        Err(NoAnswer::Declined(
            Declined::Impact {
                against: Against::Stopped,
                ..
            },
            _,
        )) => {}
        other => panic!("{other:?}"),
    }
}

/// **The successor is asked for in the write that stops the
/// curve, and routes the pair once read.** The pool the coin derives
/// against wrapped SOL is on chain and not held: in the boundary of the
/// write that completes the curve the index asks for it to be read; read,
/// and its vaults after it, it trades, the pair migrates no more, and a
/// sale goes through it.
///
/// Red: no derivation asked at the stop (the successor never asked for).
#[test]
fn the_successor_is_asked_for_in_the_write_that_stops_the_curve() {
    let (store, index, _) = parts(None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(2);
    c.successor.put(&mut chain);
    let mut asked = Vec::new();
    let keys = hubs(&mut chain);
    feed(&mut w, &mut f, &chain, &keys, 9);
    let stop = to_the_stop(&mut w, &mut f, &index, &mut chain, &c);
    index.fetch(&mut asked);
    assert!(
        asked.contains(&c.successor.key),
        "asked in the write that stopped it: {asked:?}"
    );
    // Read; then what its state lacks, asked for in turn.
    let mut slot = stop;
    for _ in 0..3 {
        slot += 1;
        read(&mut w, &mut f, &chain, &asked, slot);
        index.fetch(&mut asked);
        if asked.is_empty() {
            break;
        }
    }
    let x = index.mint(&c.coin).unwrap();
    assert!(!index.migrating(x), "its successor trades");
    assert!(index
        .stopped(x, index.mint(&WRAPPED_SOL_MINT).unwrap())
        .is_none());
    let answer = sale(&index, &c).expect("through the successor");
    assert_eq!(pools(&answer), vec![c.successor.key]);
}

/// **A migration ends three ways**: the pool the coin derives prices,
/// though it was a pool of the pair before the stop; a pool of the pair
/// first seen after the stop prices; or the slots pass. It does not end
/// on the other pool of the pair from before the stop, written again and
/// trading, nor on the successor with nothing in it.
///
/// Red: any pool of the pair ending it (the other pool from before); the
/// pools the coin derives not looked at (the successor from before the
/// stop never ends it); no end by slots.
#[test]
fn a_migration_ends_three_ways() {
    // The successor, there before the stop with nothing in it, then with
    // its reserves.
    {
        let (store, index, _) = parts(None);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let c = Coin::new(3);
        let empty = VaultsSpec {
            reserves: [0, 0],
            ..c.successor
        };
        empty.put(&mut chain);
        let s = &c.successor.state;
        let successor = [c.successor.key, s.base_vault, s.quote_vault];
        feed(&mut w, &mut f, &chain, &successor, 9);
        let stop = to_the_stop(&mut w, &mut f, &index, &mut chain, &c);
        let x = index.mint(&c.coin).unwrap();
        let sol = index.mint(&WRAPPED_SOL_MINT).unwrap();
        let mut edges = dad_search::market::Edges::new();
        assert_eq!(
            index.pair(x, sol, &mut edges),
            3,
            "the curve, the other pool, the successor"
        );
        assert!(
            index.migrating(x),
            "the pools of the pair from before the stop, the successor with nothing in it \
             among them, do not end it"
        );
        let epoch = index.epoch(x);
        let other = c.other_keys(&mut chain);
        feed(&mut w, &mut f, &chain, &other, stop + 1);
        assert!(index.migrating(x), "the pool from before does not end it");
        feed(&mut w, &mut f, &chain, &successor, stop + 2);
        assert!(index.migrating(x), "still nothing in it");
        c.successor.put(&mut chain);
        feed(&mut w, &mut f, &chain, &successor, stop + 3);
        assert!(!index.migrating(x), "the successor prices");
        assert_ne!(index.epoch(x), epoch);
    }
    // A pool of the pair the coin does not derive, first seen after.
    {
        let (store, index, _) = parts(None);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let c = Coin::new(4);
        let stop = to_the_stop(&mut w, &mut f, &index, &mut chain, &c);
        let x = index.mint(&c.coin).unwrap();
        let new = VaultsSpec::new(
            address("migrate a new pool"),
            c.coin,
            WRAPPED_SOL_MINT,
            [1 << 40, 1 << 40],
        );
        new.put(&mut chain);
        feed(
            &mut w,
            &mut f,
            &chain,
            &[new.key, new.state.base_vault, new.state.quote_vault],
            stop + 1,
        );
        assert!(
            !index.migrating(x),
            "a pool first seen after the stop prices"
        );
    }
    // The slots pass.
    {
        let (store, index, _) = parts(None);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let c = Coin::new(5);
        let stop = to_the_stop(&mut w, &mut f, &index, &mut chain, &c);
        let x = index.mint(&c.coin).unwrap();
        boundary(&mut w, &mut f, stop + SLOTS - 1);
        assert!(index.migrating(x));
        boundary(&mut w, &mut f, stop + SLOTS);
        assert!(!index.migrating(x), "{SLOTS} slots passed");
        assert!(index
            .stopped(x, index.mint(&WRAPPED_SOL_MINT).unwrap())
            .is_none());
    }
}

/// **The kept state lost three ways, the pair still migrates, and a sale
/// through the other pool is declined as unmeasured**:
///
/// - at the bound of its memo, another coin's curve stopping after it;
/// - an index started after the stop with nothing held, the curve read for
///   a request;
/// - an index started ten slots after the stop over a store that holds
///   the complete curve; past the slots, the other pool is the pair's
///   market and the sale is served.
///
/// Red: migrating said only where a state is kept.
#[test]
fn the_kept_state_lost_three_ways_and_the_pair_still_migrates() {
    // At its bound.
    {
        let laid = {
            let mut chain = Chain::new();
            let coin = Coin::new(6);
            coin.curve_at(&mut chain, TRADING);
            let curve = KIT_CURVE.open(&coin.curve.candidate(), &chain).unwrap();
            size_of_val(&*curve) as u64
        };
        let one = dad_index::KEPT_BYTES + dad_index::STATE_BYTES + dad_index::BOUND_BYTES + laid;
        let (store, index, ledger) = parts(Some(one));
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let (first, second) = (Coin::new(6), Coin::new(7));
        let stop = to_the_stop(&mut w, &mut f, &index, &mut chain, &first);
        let x = index.mint(&first.coin).unwrap();
        let sol = index.mint(&WRAPPED_SOL_MINT).unwrap();
        assert!(index.stopped(x, sol).is_some());
        let mut keys = second.other_keys(&mut chain);
        keys.push(second.curve_at(&mut chain, TRADING));
        feed(&mut w, &mut f, &chain, &keys, stop + 1);
        let mut look = Look::new();
        index.look(&[second.coin], &mut look);
        post(&mut w, &mut f, &index, &mut look, stop + 2);
        second.curve_at(&mut chain, COMPLETE);
        feed(&mut w, &mut f, &chain, &[second.curve.key()], stop + 3);
        assert!(index
            .stopped(index.mint(&second.coin).unwrap(), sol)
            .is_some());
        assert!(index.stopped(x, sol).is_none(), "forgotten at the bound");
        assert_eq!(ledger.report().part(STOPPED.name).unwrap().evicted, 1);
        assert!(index.migrating(x), "still migrating");
        assert!(
            unmeasured(&sale(&index, &first)),
            "{:?}",
            sale(&index, &first)
        );
    }
    // An index started after the stop, nothing held.
    {
        let (store, index, _) = parts(None);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let c = Coin::new(8);
        c.curve_at(&mut chain, COMPLETE);
        let mut keys = hubs(&mut chain);
        keys.extend(c.other_keys(&mut chain));
        feed(&mut w, &mut f, &chain, &keys, 20);
        let mut look = Look::new();
        index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
        assert!(look.fetch().contains(&c.curve.key()));
        let asked = look.fetch().to_vec();
        post(&mut w, &mut f, &index, &mut look, 21);
        read(&mut w, &mut f, &chain, &asked, 22);
        let x = index.mint(&c.coin).unwrap();
        assert!(index.migrating(x), "read from the accounts");
        assert!(index
            .stopped(x, index.mint(&WRAPPED_SOL_MINT).unwrap())
            .is_none());
        assert!(unmeasured(&sale(&index, &c)), "{:?}", sale(&index, &c));
    }
    // An index started ten slots after the stop, the curve held.
    {
        let (store, index, _) = parts(None);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let c = Coin::new(9);
        let mut keys = hubs(&mut chain);
        keys.extend(c.other_keys(&mut chain));
        keys.push(c.curve_at(&mut chain, COMPLETE));
        let stop = 30;
        put(&mut w, &mut f, &chain, &keys, stop, Origin::Feed);
        boundary(&mut w, &mut f, stop + 10);
        let mut look = Look::new();
        index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
        assert_eq!(look.opened(), 1);
        post(&mut w, &mut f, &index, &mut look, stop + 10);
        let x = index.mint(&c.coin).unwrap();
        assert!(index.migrating(x), "read from the accounts");
        assert!(unmeasured(&sale(&index, &c)), "{:?}", sale(&index, &c));
        // Past the slots the other pool is the pair's market.
        boundary(&mut w, &mut f, stop + SLOTS);
        assert!(!index.migrating(x));
        assert_eq!(pools(&sale(&index, &c).unwrap()), vec![c.other.key]);
    }
}

/// **What a reader finds while a boundary publishes**: the kit's pools of
/// vaults, whose module, when it opens the pool at [`Watched::pool`],
/// quotes a sale of [`Watched::coin`] on the index and notes the answer.
/// Its canonical pool a coin derives, or, where it says not, a second tier
/// (as [`Succeeding`]).
struct Watching {
    derives: bool,
}

/// What [`Watching`] watches for, and what it saw.
#[derive(Default)]
struct Watched {
    index: Option<Arc<Index>>,
    pool: Option<Address>,
    coin: Option<Address>,
    seen: Vec<(bool, bool, Result<Answer, NoAnswer>)>,
}

fn watched() -> &'static Mutex<Watched> {
    static WATCHED: OnceLock<Mutex<Watched>> = OnceLock::new();
    WATCHED.get_or_init(Mutex::default)
}

/// Held by a test that watches for as long as it runs: one at a time.
fn watching() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

static WATCHING: Watching = Watching { derives: true };
static WATCHING_SUCCEEDING: Watching = Watching { derives: false };

impl Venue for Watching {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }

    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        if self.derives {
            KIT_VAULTS.derive(mint)
        } else {
            Vec::new()
        }
    }

    fn successors(&self, coin: &Address) -> Vec<Candidate> {
        if self.derives {
            Vec::new()
        } else {
            KIT_VAULTS.derive(coin)
        }
    }

    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        KIT_VAULTS.pool_of(role, data)
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        KIT_VAULTS.scan(mint)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let mut w = watched().lock().unwrap();
        if w.pool == Some(at.pool) {
            if let (Some(index), Some(coin)) = (w.index.clone(), w.coin) {
                let x = index.mint(&coin).unwrap();
                let sol = index.mint(&WRAPPED_SOL_MINT).unwrap();
                let sale = quote_in(&index, coin, WRAPPED_SOL_MINT, SALE, 1);
                w.seen
                    .push((index.migrating(x), index.stopped(x, sol).is_some(), sale));
            }
        }
        drop(w);
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// **A reader in the boundary that stops a curve finds its pair
/// migrating** (the stop is published before the curve's new state): a
/// pool first written in that boundary, and published after the curve,
/// has its module quote the sale through the other pool while it is
/// opened; the kept state and the word are there, and the sale is
/// declined against the curve's last price.
///
/// Red: the stop seen at the boundary's end, after the curve's new state
/// (the sale served through the other pool, the pair not migrating).
#[test]
fn a_reader_in_the_boundary_that_stops_a_curve_finds_its_pair_migrating() {
    let _one = watching();
    let (store, index, _) = parts_on(None, registry(&WATCHING));
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(10);
    let mut keys = hubs(&mut chain);
    keys.extend(c.other_keys(&mut chain));
    keys.push(c.curve_at(&mut chain, TRADING));
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    post(&mut w, &mut f, &index, &mut look, 11);
    let curve = c.curve_at(&mut chain, MOVED);
    feed(&mut w, &mut f, &chain, &[curve], 12);
    // A pool numbered after the curve, first written with the stop.
    let late = VaultsSpec::new(
        address("migrate a late pool"),
        address("migrate late base"),
        address("migrate late quote"),
        [5, 6],
    );
    late.put(&mut chain);
    c.curve_at(&mut chain, COMPLETE);
    *watched().lock().unwrap() = Watched {
        index: Some(index.clone()),
        pool: Some(late.key),
        coin: Some(c.coin),
        seen: Vec::new(),
    };
    let s = &late.state;
    feed(
        &mut w,
        &mut f,
        &chain,
        &[curve, late.key, s.base_vault, s.quote_vault],
        13,
    );
    let seen = std::mem::take(&mut watched().lock().unwrap().seen);
    *watched().lock().unwrap() = Watched::default();
    let (migrating, kept, sale) = seen
        .first()
        .expect("the late pool was opened in the boundary");
    assert!(*migrating && *kept, "{seen:?}");
    match sale {
        Err(NoAnswer::Declined(
            Declined::Impact {
                against: Against::Stopped,
                ..
            },
            _,
        )) => {}
        other => panic!("a sale served while the curve stops: {other:?}"),
    }
}

/// **A curve that stops from missing an account asks for its successor,
/// and its pair migrates**, keeping nothing: its coin's mint went off
/// chain at the write before (the curve absent it), and came back with
/// the write that completes the curve. The pair migrates from that write,
/// no state is kept (none priced since), the successor is asked for, and
/// a sale through the other pool is declined as unmeasured.
///
/// Red: a stop seen only after a state that traded (no migration, no
/// successor asked).
#[test]
fn a_curve_that_stops_from_missing_an_account_makes_its_pair_migrate() {
    let (store, index, _) = parts(None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(11);
    let mut keys = hubs(&mut chain);
    keys.extend(c.other_keys(&mut chain));
    let curve = c.curve_at(&mut chain, TRADING);
    keys.push(curve);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    post(&mut w, &mut f, &index, &mut look, 11);
    let mut asked = Vec::new();
    index.fetch(&mut asked);
    chain.gone(c.coin);
    feed(&mut w, &mut f, &chain, &[c.coin], 12);
    let x = index.mint(&c.coin).unwrap();
    let sol = index.mint(&WRAPPED_SOL_MINT).unwrap();
    let mut edges = dad_search::market::Edges::new();
    index.pair(x, sol, &mut edges);
    let held = edges
        .iter()
        .filter_map(|e| index.pool(e.pool))
        .find(|p| p.held().key == curve)
        .unwrap();
    assert_eq!(
        *held.held().status,
        dad_search::market::Status::Absent(c.coin)
    );
    chain.put(c.coin, Mint::spl(6).account());
    c.curve_at(&mut chain, COMPLETE);
    feed(&mut w, &mut f, &chain, &[c.coin, curve], 13);
    assert!(index.migrating(x), "the pair migrates");
    assert!(
        index.stopped(x, sol).is_none(),
        "nothing priced since: nothing kept"
    );
    index.fetch(&mut asked);
    assert!(
        asked.contains(&c.successor.key),
        "its successor asked for: {asked:?}"
    );
    assert!(unmeasured(&sale(&index, &c)), "{:?}", sale(&index, &c));
}

/// **A graduated coin's look hands the writer nothing**: its curve is
/// complete and its successor trades. The first look derives the coin
/// and opens the curve; every later look finds what the index knows, and
/// hands it no work (no boundary forced on the writer for each request
/// of such a coin).
///
/// Red: a look handing over every coin whose curve it finds stopped.
#[test]
fn a_graduated_coins_look_hands_the_writer_nothing() {
    let (store, index, _) = parts(None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(12);
    let mut keys = hubs(&mut chain);
    c.successor.put(&mut chain);
    let s = &c.successor.state;
    keys.extend([c.successor.key, s.base_vault, s.quote_vault, c.coin]);
    keys.push(c.curve_at(&mut chain, COMPLETE));
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    assert_eq!(look.opened(), 1);
    let work = look.work(&index).expect("the first look derives and opens");
    work(&mut w, &mut f);
    boundary(&mut w, &mut f, 11);
    let x = index.mint(&c.coin).unwrap();
    assert!(!index.migrating(x), "its successor trades");
    for slot in 12..15 {
        index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
        assert_eq!((look.opened(), look.derivations()), (0, 0));
        assert!(
            look.work(&index).is_none(),
            "nothing the index does not know"
        );
        boundary(&mut w, &mut f, slot);
    }
    assert_eq!(pools(&sale(&index, &c).unwrap()), vec![c.successor.key]);
}

/// **A curve read complete makes its pair migrate unless its successor
/// trades.** An index that never saw the stop reads the complete curve
/// for a request, its other market a fair pool no derivation names:
///
/// - its successor trading: the pair does not migrate, and the sale is
///   served;
/// - its successor on chain with nothing in it, or not on chain: the pair
///   migrates from the read, and the sale through the other pool is
///   declined as unmeasured;
/// - the stop held as the feed wrote it, more than `stopped_slots` before
///   the head (the slot of the copy is the write's): no migration.
///
/// Red: a curve read complete making its pair migrate whatever its
/// successor does.
#[test]
fn a_curve_read_complete_makes_its_pair_migrate_unless_its_successor_trades() {
    // successor: Some(reserves) on chain, None not on chain.
    let run = |n: u32, successor: Option<[u64; 2]>| {
        let (store, index, _) = parts(None);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let c = Coin::new(n);
        let fair = VaultsSpec {
            key: address(&format!("migrate a fair pool {n}")),
            ..c.other.fee(25)
        };
        fair.put(&mut chain);
        let mut keys = hubs(&mut chain);
        keys.extend([
            fair.key,
            fair.state.base_vault,
            fair.state.quote_vault,
            c.coin,
        ]);
        // The successor, held before the curve is read: a pool of the
        // pair from before, which only its being derived can count.
        if let Some(reserves) = successor {
            VaultsSpec {
                reserves,
                ..c.successor
            }
            .put(&mut chain);
            let s = &c.successor.state;
            keys.extend([c.successor.key, s.base_vault, s.quote_vault]);
        }
        c.curve_at(&mut chain, COMPLETE);
        feed(&mut w, &mut f, &chain, &keys, 100_000);
        let mut look = Look::new();
        index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
        let mut asked = look.fetch().to_vec();
        post(&mut w, &mut f, &index, &mut look, 100_001);
        // What the look asks for, read, and what that lacks after it.
        for slot in 100_002..100_005 {
            read(&mut w, &mut f, &chain, &asked, slot);
            index.fetch(&mut asked);
        }
        let x = index.mint(&c.coin).unwrap();
        (index.migrating(x), sale(&index, &c), c, fair)
    };
    let (migrating, answer, c, _) = run(13, Some(c_reserves()));
    assert!(!migrating, "its successor trades");
    assert_eq!(pools(&answer.unwrap()), vec![c.successor.key]);
    let (migrating, answer, ..) = run(14, Some([0, 0]));
    assert!(
        migrating && unmeasured(&answer),
        "nothing in its successor: {answer:?}"
    );
    let (migrating, answer, ..) = run(15, None);
    assert!(
        migrating && unmeasured(&answer),
        "no successor on chain: {answer:?}"
    );

    // The stop as the feed wrote it, long before the head.
    let (store, index, _) = parts(None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(16);
    let mut keys = hubs(&mut chain);
    keys.extend(c.other_keys(&mut chain));
    keys.push(c.curve_at(&mut chain, COMPLETE));
    put(&mut w, &mut f, &chain, &keys, 30, Origin::Feed);
    boundary(&mut w, &mut f, 30 + SLOTS + 5);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    post(&mut w, &mut f, &index, &mut look, 30 + SLOTS + 6);
    assert!(
        !index.migrating(index.mint(&c.coin).unwrap()),
        "the stop is older than the slots"
    );
}

/// **A migration ends once its successor prices, whatever is published**
/// (after a restart, a coin's quotes were declined `impact_unknown`, the
/// pair `migrating`, for minutes, until the AMM pool's own account
/// was written). The
/// successor is held and trades; the curve is read complete at a boundary
/// where nothing can price, the clock held more than 256 slots behind the
/// head, as between a start's first slot and its first `Clock`: the pair
/// migrates. At the next boundary the clock is held again and nothing of
/// the coin's is written: the migration ends, and the sale is served
/// through the successor.
///
/// Red without the rule: a migration is looked at again only where a pool
/// of its coin is published, here never before `stopped_slots`.
#[test]
fn a_migration_ends_once_its_successor_prices_whatever_is_published() {
    let (store, index, _) = parts(None);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(17);
    let mut keys = hubs(&mut chain);
    keys.extend(c.other_keys(&mut chain));
    VaultsSpec {
        reserves: c_reserves(),
        ..c.successor
    }
    .put(&mut chain);
    let s = &c.successor.state;
    keys.extend([c.successor.key, s.base_vault, s.quote_vault]);
    c.curve_at(&mut chain, COMPLETE);
    feed(&mut w, &mut f, &chain, &keys, 100_000);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    let mut asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 100_001);
    // The head 400 slots past the clock held, no clock written: the
    // curve read there.
    fn stale(w: &mut Writer<'_>, f: &mut IndexFollower, slot: u64) {
        w.slot(&SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        });
        f.boundary(w);
    }
    let at = 100_401;
    stale(&mut w, &mut f, at);
    for slot in at + 1..at + 4 {
        put(&mut w, &mut f, &chain, &asked, slot, Origin::Read);
        stale(&mut w, &mut f, slot);
        index.fetch(&mut asked);
    }
    assert!(store.clock().is_none());
    let x = index.mint(&c.coin).unwrap();
    assert!(index.migrating(x), "nothing priced at the stop");
    // The clock again, nothing of the coin's written.
    boundary(&mut w, &mut f, at + 4);
    assert!(!index.migrating(x), "its successor prices");
    assert_eq!(pools(&sale(&index, &c).unwrap()), vec![c.successor.key]);
}

/// The successor's reserves, as [`Coin`] puts them.
fn c_reserves() -> [u64; 2] {
    Coin::new(0).successor.reserves
}

/// **The successor is wanted at the stop, so a read of its absence then
/// is held**: the look that opened the curve asked for the coin's
/// canonical pool, read not on chain; the store at its limit forgot that
/// absence. When the curve completes, the stop wants the pool again and
/// asks for it: its absence read is held, and the coin is looked at in
/// full.
///
/// Red: the successor asked for and not wanted at the stop (its absence
/// read is dropped).
#[test]
fn the_successor_is_wanted_at_the_stop_and_its_absence_is_held() {
    let (store, index, ledger) = parts_at(96 * 1_024);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(17);
    let mut keys = hubs(&mut chain);
    keys.extend(c.other_keys(&mut chain));
    let curve = c.curve_at(&mut chain, TRADING);
    keys.push(curve);
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    let asked = look.fetch().to_vec();
    assert!(asked.contains(&c.successor.key));
    post(&mut w, &mut f, &index, &mut look, 11);
    read(&mut w, &mut f, &chain, &asked, 12);
    assert!(matches!(store.get(&c.successor.key), Got::Absent(_)));
    // The store at its limit forgets the absence, the pair's pools and the
    // hubs kept fresh.
    let mut n = 0u32;
    while !matches!(store.get(&c.successor.key), Got::NotHeld) {
        n += 1;
        assert!(n < 5_000, "the store never forgot the absence");
        let slot = 20 + u64::from(n);
        let filler = CurveSpec::new(coin(60_000 + n)).put(&mut chain);
        put(&mut w, &mut f, &chain, &[filler], slot, Origin::Feed);
        put(&mut w, &mut f, &chain, &keys, slot, Origin::Feed);
        let s = store.clone();
        w.sweep(SWEEP_ROWS, &mut |victim| f.forget(&s, victim));
        boundary(&mut w, &mut f, slot);
    }
    assert!(ledger.report().part("store.rows").unwrap().evicted > 0);
    let slot = 20 + u64::from(n) + 1;
    c.curve_at(&mut chain, COMPLETE);
    feed(&mut w, &mut f, &chain, &[curve], slot);
    let mut asked = Vec::new();
    index.fetch(&mut asked);
    assert!(asked.contains(&c.successor.key));
    read(&mut w, &mut f, &chain, &asked, slot + 1);
    assert!(
        matches!(store.get(&c.successor.key), Got::Absent(_)),
        "the absence read after the stop is held"
    );
    assert!(index.migrating(index.mint(&c.coin).unwrap()));
}

/// **The kit's pools of vaults, their canonical pool a second tier**: a
/// venue whose pool of a coin against wrapped SOL is not one the coin
/// derives, but one a curve of the coin migrates into
/// (`Venue::successors`), as a pool of another venue's program a curve
/// migrates into by a config.
struct Succeeding;

static SUCCEEDING: Succeeding = Succeeding;

impl Venue for Succeeding {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }

    fn successors(&self, coin: &Address) -> Vec<Candidate> {
        KIT_VAULTS.derive(coin)
    }

    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        KIT_VAULTS.pool_of(role, data)
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        KIT_VAULTS.scan(mint)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// **The kit's pools of vaults, named by a coin and a quote only**: a
/// venue whose canonical pool of a coin is not one the coin derives, but
/// the pool a curve of the coin quoted in that mint migrates into
/// (`Venue::successors_in`), as an AMM's pool of a curve quoted in a
/// token.
struct Quoted;

static QUOTED: Quoted = Quoted;

impl Venue for Quoted {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }

    fn successors_in(&self, coin: &Address, quote: &Address) -> Vec<Candidate> {
        match *quote == WRAPPED_SOL_MINT {
            true => KIT_VAULTS.derive(coin),
            false => Vec::new(),
        }
    }

    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        KIT_VAULTS.pool_of(role, data)
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        KIT_VAULTS.scan(mint)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// **A curve migrates into the pool of its own quote that its coin does
/// not derive** (a curve quoted in a token other than SOL or USDC, whose
/// AMM pool is derived with that quote only: after every restart the
/// curve was read complete, the pair migrated for `stopped_slots`, and a
/// quote of SOL to the coin was declined `impact_unknown` for minutes).
/// The successor is held and
/// trades, a pool of the pair from before the read that only its being a
/// successor can count; the curve is read complete: the pair does not
/// migrate, and the sale goes through the successor.
///
/// Red: the successor unknown, the pair migrates and the sale through
/// any pool of it is declined as unmeasured.
#[test]
fn a_curve_migrates_into_the_pool_of_its_own_quote_its_coin_does_not_derive() {
    let (store, index, _) = parts_on(None, registry(&QUOTED));
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(40);
    let mut keys = hubs(&mut chain);
    VaultsSpec {
        reserves: c_reserves(),
        ..c.successor
    }
    .put(&mut chain);
    let s = &c.successor.state;
    keys.extend([c.successor.key, s.base_vault, s.quote_vault, c.coin]);
    c.curve_at(&mut chain, COMPLETE);
    feed(&mut w, &mut f, &chain, &keys, 100_000);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    let mut asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 100_001);
    for slot in 100_002..100_005 {
        read(&mut w, &mut f, &chain, &asked, slot);
        index.fetch(&mut asked);
    }
    let x = index.mint(&c.coin).unwrap();
    let answer = sale(&index, &c);
    assert!(!index.migrating(x), "{answer:?}");
    assert_eq!(pools(&answer.unwrap()), vec![c.successor.key]);
}

/// **The kit's curves, that say how far they are in their move**
/// (`Pool::moved`), by the fee of the curve, and name the pool they move to
/// (`Pool::successor`): one of the kit's vaults their coin does not derive.
struct Moving;

static MOVING: Moving = Moving;

/// The fees of a curve that waits for its migration, and of one that
/// migrated.
const WAITS: u16 = 101;
const LANDED: u16 = 102;
/// What such a curve raised.
const RAISED: u64 = 30_000_000_000;

/// The pool the curve of `coin` names.
fn named(coin: &Address) -> Address {
    address(&format!("migrate named by {coin}"))
}

impl Venue for Moving {
    fn info(&self) -> &'static Info {
        KIT_CURVE.info()
    }

    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        KIT_CURVE.derive(mint)
    }

    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        KIT_CURVE.pool_of(role, data)
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_CURVE.names(role, data)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_CURVE.trading(role, data)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let state = CurveState::decode(&accounts.account(&at.pool)?.data).unwrap();
        Ok(Arc::new(Says {
            inner: KIT_CURVE.open(at, accounts)?,
            fee_bps: state.fee_bps,
        }))
    }

    fn row(&self) -> Row {
        KIT_CURVE.row()
    }
}

struct Says {
    inner: Arc<dyn Pool>,
    fee_bps: u16,
}

impl Pool for Says {
    fn info(&self) -> &'static Info {
        self.inner.info()
    }

    fn key(&self) -> Address {
        self.inner.key()
    }

    fn pair(&self) -> Pair {
        self.inner.pair()
    }

    fn moved(&self) -> Moved {
        match self.fee_bps {
            WAITS => Moved::Waits,
            LANDED => Moved::Landed { raised: RAISED },
            _ => Moved::Unsaid,
        }
    }

    fn successor(&self) -> Option<(Address, Address)> {
        Some((KIT_VAULTS.info().program, named(&self.pair().base.mint)))
    }

    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        self.inner.reads(input, walk, accounts)
    }

    fn quote(&self, q: &Query<'_>) -> Result<dad_venue::Quoted, Refusal> {
        self.inner.quote(q)
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.inner.at_spot(q)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }
}

/// A curve that completed, its fee saying how far it is in its move.
const fn completed(fee_bps: u16) -> CurveState {
    CurveState {
        fee_bps,
        ..COMPLETE
    }
}

/// **The index of a request that reads the curve of `c` complete**, as
/// `fee_bps` says it, with `pools` on chain and held before it: nothing of
/// the curve's trading was seen.
struct ReadComplete {
    w: Writer<'static>,
    index: Arc<Index>,
    chain: Chain,
    f: IndexFollower,
}

fn read_complete(
    c: &Coin,
    fee_bps: u16,
    pools: &[VaultsSpec],
    later: &[VaultsSpec],
) -> ReadComplete {
    let registry = Registry::new([&MOVING as &'static dyn Venue, &SUCCEEDING]).unwrap();
    let (store, index, _) = parts_on(None, Arc::new(registry));
    // A store has one writer, and it is the store's borrow.
    let store: &'static Store = Box::leak(Box::new(store));
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let mut keys = hubs(&mut chain);
    keys.push(c.coin);
    for pool in pools {
        pool.put(&mut chain);
        keys.extend(accounts_of(pool));
    }
    for pool in later {
        pool.put(&mut chain);
    }
    c.curve_at(&mut chain, completed(fee_bps));
    feed(&mut w, &mut f, &chain, &keys, 100_000);
    let mut look = Look::new();
    index.look(&[c.coin, WRAPPED_SOL_MINT], &mut look);
    let mut asked = look.fetch().to_vec();
    post(&mut w, &mut f, &index, &mut look, 100_001);
    for slot in 100_002..100_008 {
        read(&mut w, &mut f, &chain, &asked, slot);
        index.fetch(&mut asked);
    }
    ReadComplete { w, index, chain, f }
}

fn accounts_of(pool: &VaultsSpec) -> [Address; 3] {
    [pool.key, pool.state.base_vault, pool.state.quote_vault]
}

impl ReadComplete {
    fn migrating(&self, c: &Coin) -> bool {
        self.index.migrating(self.index.mint(&c.coin).unwrap())
    }

    /// Writes `pools`, and the curve of `c` as `fee_bps` says it, at `slot`.
    fn then(&mut self, c: &Coin, fee_bps: u16, pools: &[VaultsSpec], slot: u64) {
        let mut keys = vec![c.curve_at(&mut self.chain, completed(fee_bps))];
        for pool in pools {
            pool.put(&mut self.chain);
            keys.extend(accounts_of(pool));
        }
        feed(&mut self.w, &mut self.f, &self.chain, &keys, slot);
    }
}

/// A pool of the coin of `c` no derivation names, opened by whoever, which
/// holds `quote` of wrapped SOL.
fn opened(c: &Coin, name: &str, quote: u64) -> VaultsSpec {
    VaultsSpec::new(
        address(&format!("migrate {name} {}", c.coin)),
        c.coin,
        WRAPPED_SOL_MINT,
        [900_000_000_000_000, quote],
    )
}

/// **A curve read after it migrated, its pool listed before the read**: the
/// pair does not migrate where a pool of it holds what the curve raised, and
/// the sale goes through that pool. A pool of the pair that holds less than
/// half of that is anybody's: the pair migrates, and the sale is declined as
/// unmeasured, until the curve's own pool comes.
///
/// Red: a pool from before the read never ending the migration, the pair
/// declined for `stopped_slots`; or any pool ending it.
#[test]
fn a_curve_that_says_it_moved_has_its_market_in_the_pool_that_holds_its_raise() {
    let c = Coin::new(50);
    let moved_to = opened(&c, "moved to", RAISED / 2);
    let now = read_complete(&c, LANDED, &[moved_to], &[]);
    let answer = sale(&now.index, &c);
    assert!(!now.migrating(&c), "{answer:?}");
    assert_eq!(pools(&answer.unwrap()), vec![moved_to.key]);

    let c = Coin::new(51);
    let anybodys = opened(&c, "anybody's", RAISED / 2 - 1);
    let mut now = read_complete(&c, LANDED, &[anybodys], &[]);
    let answer = sale(&now.index, &c);
    assert!(now.migrating(&c) && unmeasured(&answer), "{answer:?}");
    now.then(&c, LANDED, &[opened(&c, "moved to", RAISED)], 100_010);
    assert!(!now.migrating(&c), "the pool it moved to prices");
}

/// **While the curve says it waits, no pool ends the migration**: not one
/// from before, as deep as the raise, at the address the curve
/// names, which anybody can open first, nor one opened after the stop. Once
/// the curve says it moved, its pool does.
///
/// Red: the pools looked at whatever the curve says.
#[test]
fn a_curve_that_waits_for_its_migration_is_ended_by_no_pool() {
    let c = Coin::new(52);
    let squatted = VaultsSpec {
        key: named(&c.coin),
        ..opened(&c, "squatted", RAISED)
    };
    let mut now = read_complete(&c, WAITS, &[squatted], &[]);
    let answer = sale(&now.index, &c);
    assert!(now.migrating(&c) && unmeasured(&answer), "{answer:?}");
    now.then(&c, WAITS, &[opened(&c, "after the stop", RAISED)], 100_010);
    assert!(now.migrating(&c), "a pool opened after the stop");
    now.then(&c, LANDED, &[], 100_011);
    assert!(!now.migrating(&c), "it moved");
}

/// **The pool a curve names is asked for when the curve stops**, where no
/// venue gives it from the coin: a config of its platform's own choice. Read,
/// it prices, and the sale goes through it in the same request's reads.
///
/// Red: nothing names it, and the pair migrates for `stopped_slots`.
#[test]
fn the_pool_a_curve_names_is_read_when_the_curve_stops() {
    let c = Coin::new(53);
    let successor = VaultsSpec {
        key: named(&c.coin),
        ..opened(&c, "named", 1_000_000_000)
    };
    let now = read_complete(&c, LANDED, &[], &[successor]);
    let answer = sale(&now.index, &c);
    assert!(!now.migrating(&c), "{answer:?}");
    assert_eq!(pools(&answer.unwrap()), vec![successor.key]);
}

/// **A coin with a pool that trades derives no successor**: its curve
/// trades and so does its other pool; the look derives the curve and
/// nothing of the second tier, and asks for nothing of it. Once the curve
/// completed, the other pool still trades: a look derives nothing more
/// either. What a coin migrated or not costs a request is what it cost
/// before the second tier.
///
/// Red: the second tier derived for every coin (a succession counted,
/// the successor asked for).
#[test]
fn a_coin_with_a_pool_that_trades_derives_no_successor() {
    let (store, index, _) = parts_on(None, registry(&SUCCEEDING));
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(30);
    let mut keys = hubs(&mut chain);
    keys.extend(c.other_keys(&mut chain));
    keys.push(c.curve_at(&mut chain, TRADING));
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[c.coin], &mut look);
    assert_eq!((look.derivations(), look.successions()), (3, 0));
    assert!(!look.fetch().contains(&c.successor.key));
    post(&mut w, &mut f, &index, &mut look, 11);
    let curve = c.curve_at(&mut chain, COMPLETE);
    feed(&mut w, &mut f, &chain, &[curve], 12);
    let mut asked = Vec::new();
    index.fetch(&mut asked);
    read(&mut w, &mut f, &chain, &asked, 13);
    index.look(&[c.coin], &mut look);
    assert_eq!((look.derivations(), look.successions()), (0, 0));
    assert!(look.fetch().is_empty());
}

/// **A coin whose curve completed and whose other pool is stopped reads
/// its successors in one more round**: the store holds the coin's curve,
/// complete, as the feed left it, and nothing named the coin; its one
/// other pool is stopped by its owner; the pool its curve migrated into
/// is on chain and not held. A request's look opens the curve, finds that
/// nothing of the coin trades, derives the second tier and asks for the
/// pool to be read; until it is, the coin is not looked at in full. Read,
/// the coin is looked at in full, the pool is listed and a sale goes
/// through it; the next look derives nothing: the memo holds the second
/// tier with the coin.
///
/// Red: no second round (the pool never asked for, the coin looked at in
/// full with no pool that trades).
#[test]
fn a_coin_whose_curve_completed_reads_its_successors_in_one_more_round() {
    let (store, index, _) = parts_on(None, registry(&SUCCEEDING));
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(31);
    c.successor.put(&mut chain);
    let other = c.other.stopped(true);
    other.put(&mut chain);
    let s = &other.state;
    let mut keys = hubs(&mut chain);
    keys.extend([other.key, s.base_vault, s.quote_vault, c.coin]);
    keys.push(c.curve_at(&mut chain, COMPLETE));
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[c.coin], &mut look);
    assert_eq!(look.opened(), 1, "the curve, from the store");
    assert_eq!(look.successions(), 3, "the second tier, once a venue");
    assert_eq!(look.fetch(), [c.successor.key]);
    assert_eq!(look.looked(&c.coin), Looked::Fetching);
    post(&mut w, &mut f, &index, &mut look, 11);
    assert_eq!(index.looked(&c.coin), Looked::Fetching);
    let mut asked = vec![c.successor.key];
    let mut slot = 12;
    for _ in 0..3 {
        read(&mut w, &mut f, &chain, &asked, slot);
        slot += 1;
        index.look(&[c.coin], &mut look);
        assert_eq!(
            (look.derivations(), look.successions()),
            (0, 0),
            "the memo holds both tiers"
        );
        asked = look.fetch().to_vec();
        post(&mut w, &mut f, &index, &mut look, slot);
        slot += 1;
        if asked.is_empty() {
            break;
        }
    }
    assert_eq!(index.looked(&c.coin), Looked::Complete);
    let answer = sale(&index, &c).expect("through the pool the curve migrated into");
    assert_eq!(pools(&answer), vec![c.successor.key]);
}

/// **A curve that stops asks for the pools it migrates into**: the coin's
/// canonical pool, a second tier here, is on chain and not held; in the
/// boundary of the write that completes the curve the index asks for it
/// to be read; read, it trades, the pair migrates no more, and a sale goes
/// through it.
///
/// Red: the stop asking for what the coin derives alone (the pool never
/// asked for, the pair migrating to its end).
#[test]
fn a_curve_that_stops_asks_for_the_pools_it_migrates_into() {
    let (store, index, _) = parts_on(None, registry(&SUCCEEDING));
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(32);
    c.successor.put(&mut chain);
    let keys = hubs(&mut chain);
    feed(&mut w, &mut f, &chain, &keys, 9);
    let stop = to_the_stop(&mut w, &mut f, &index, &mut chain, &c);
    let x = index.mint(&c.coin).unwrap();
    assert!(index.migrating(x));
    let mut asked = Vec::new();
    index.fetch(&mut asked);
    assert!(
        asked.contains(&c.successor.key),
        "asked in the write that stopped it: {asked:?}"
    );
    let mut slot = stop;
    for _ in 0..3 {
        slot += 1;
        read(&mut w, &mut f, &chain, &asked, slot);
        index.fetch(&mut asked);
        if asked.is_empty() {
            break;
        }
    }
    assert!(!index.migrating(x), "the pool it migrated into trades");
    let answer = sale(&index, &c).expect("through the pool it migrated into");
    assert_eq!(pools(&answer), vec![c.successor.key]);
}

/// **A pool found as the second tier that stops does not make its pair
/// migrate**: the pool the curve migrated into, read and trading, then
/// stopped by its owner. Of a venue whose coin derives it (the kit's own
/// pools of vaults), the same stop makes the pair migrate: only what a
/// coin derives does.
///
/// Red: a pool found as the second tier taken as one its coin derives (the
/// pair migrating).
#[test]
fn a_pool_found_as_a_successor_that_stops_does_not_make_its_pair_migrate() {
    for (venue, migrates, found) in [
        (&SUCCEEDING as &'static dyn Venue, false, "a successor"),
        (&KIT_VAULTS, true, "derived"),
    ] {
        let (store, index, _) = parts_on(None, registry(venue));
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut chain = Chain::new();
        let c = Coin::new(33);
        c.successor.put(&mut chain);
        chain.put(c.coin, Mint::spl(6).account());
        let mut keys = hubs(&mut chain);
        keys.push(c.coin);
        keys.push(c.curve_at(&mut chain, COMPLETE));
        feed(&mut w, &mut f, &chain, &keys, 10);
        // A request finds the pool: by the second tier, or as the coin's.
        let mut look = Look::new();
        index.look(&[c.coin], &mut look);
        let mut asked = look.fetch().to_vec();
        post(&mut w, &mut f, &index, &mut look, 11);
        let mut slot = 12;
        while !asked.is_empty() && slot < 20 {
            read(&mut w, &mut f, &chain, &asked, slot);
            index.look(&[c.coin], &mut look);
            asked = look.fetch().to_vec();
            post(&mut w, &mut f, &index, &mut look, slot + 1);
            slot += 2;
        }
        let x = index.mint(&c.coin).unwrap();
        assert!(sale(&index, &c).is_ok(), "{found}");
        assert!(!index.migrating(x));
        // Its owner stops it.
        let s = &c.successor.state;
        c.successor.stopped(true).put(&mut chain);
        let stopped = [c.successor.key, s.base_vault, s.quote_vault];
        feed(&mut w, &mut f, &chain, &stopped, slot);
        assert_eq!(index.migrating(x), migrates, "{found}");
    }
}

/// **A pool no coin derives that stops reads the coin's second tier**:
/// the coin trades in one pool listed by its account and derived from
/// nothing, as a launch curve that names its coin is. A request looked at
/// the coin in full: its derived curve is not on chain, and with a pool
/// that trades no second tier was derived. The pool's curve then
/// migrates: the pool it moves to comes on chain, the store holds nothing
/// of it, and the pool stops. A reader in the boundary of that write, past
/// the stop's new state, finds the coin not looked at in full: a sale
/// says "fetching", not "no route". At that boundary the new pool is
/// asked for; a request's looks read it, and the sale goes through it.
///
/// Red: the stop of a pool no coin derives doing nothing (the coin looked
/// at in full, the sale "no route", the new pool never asked for); the
/// coin's word set only when it is worked out at the boundary's end (the
/// reader in the boundary told "no route").
#[test]
fn a_pool_no_coin_derives_that_stops_reads_the_coins_successors() {
    let _one = watching();
    let (store, index, _) = parts_on(None, registry(&WATCHING_SUCCEEDING));
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let c = Coin::new(34);
    let mut keys = hubs(&mut chain);
    keys.extend(c.other_keys(&mut chain));
    feed(&mut w, &mut f, &chain, &keys, 10);
    let mut look = Look::new();
    index.look(&[c.coin], &mut look);
    assert_eq!((look.derivations(), look.successions()), (3, 0));
    let mut asked = look.fetch().to_vec();
    assert!(!asked.contains(&c.successor.key));
    post(&mut w, &mut f, &index, &mut look, 11);
    let mut slot = 12;
    while !asked.is_empty() && slot < 20 {
        read(&mut w, &mut f, &chain, &asked, slot);
        index.look(&[c.coin], &mut look);
        asked = look.fetch().to_vec();
        post(&mut w, &mut f, &index, &mut look, slot + 1);
        slot += 2;
    }
    assert_eq!(index.looked(&c.coin), Looked::Complete);
    assert_eq!(pools(&sale(&index, &c).unwrap()), vec![c.other.key]);
    // The curve migrates: its new pool on chain, the old one stopped, and
    // a pool numbered after it first written in the same boundary.
    c.successor.put(&mut chain);
    c.other.stopped(true).put(&mut chain);
    let late = VaultsSpec::new(
        address("migrate a later pool"),
        address("migrate later base"),
        address("migrate later quote"),
        [5, 6],
    );
    late.put(&mut chain);
    *watched().lock().unwrap() = Watched {
        index: Some(index.clone()),
        pool: Some(late.key),
        coin: Some(c.coin),
        seen: Vec::new(),
    };
    let s = &late.state;
    let written = [c.other.key, late.key, s.base_vault, s.quote_vault];
    feed(&mut w, &mut f, &chain, &written, slot);
    let seen = std::mem::take(&mut watched().lock().unwrap().seen);
    *watched().lock().unwrap() = Watched::default();
    let (_, _, within) = seen
        .first()
        .expect("the later pool was opened in the boundary");
    assert!(matches!(within, Err(NoAnswer::Fetching(_))), "{seen:?}");
    assert!(matches!(store.get(&c.successor.key), Got::NotHeld));
    assert_eq!(index.looked(&c.coin), Looked::Fetching);
    assert!(matches!(sale(&index, &c), Err(NoAnswer::Fetching(_))));
    let mut asked = Vec::new();
    index.fetch(&mut asked);
    assert!(
        asked.contains(&c.successor.key),
        "asked in the write that stopped it: {asked:?}"
    );
    // A request's looks, as the cold quote runs them.
    index.look(&[c.coin], &mut look);
    assert_eq!((look.derivations(), look.successions()), (0, 0));
    let mut asked = look.fetch().to_vec();
    assert!(asked.contains(&c.successor.key));
    post(&mut w, &mut f, &index, &mut look, slot + 1);
    slot += 2;
    while !asked.is_empty() && slot < 40 {
        read(&mut w, &mut f, &chain, &asked, slot);
        index.look(&[c.coin], &mut look);
        asked = look.fetch().to_vec();
        post(&mut w, &mut f, &index, &mut look, slot + 1);
        slot += 2;
    }
    assert_eq!(index.looked(&c.coin), Looked::Complete);
    let answer = sale(&index, &c).expect("through the pool the curve migrated into");
    assert_eq!(pools(&answer), vec![c.successor.key]);
}
