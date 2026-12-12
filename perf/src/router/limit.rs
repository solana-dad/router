//! **The limit**: what the store's ledger says it holds against what the
//! allocator holds for it ([`accounted`]), what one step of forgetting
//! costs (`store.sweep.4096`, the measure the cutoff's floor of 150 slots
//! waits on), what a quote's stamp of its pool costs (`store.used`), and
//! what a write with room made first costs (`store.put_room.165`, where
//! it fits; `store.put_room.full`, a new account forgetting one alone).
//!
//! The store charges its parts of the ledger at what the allocator holds:
//! the bytes of every structure its rows live in, as they grow, and each
//! account's bytes at their allocation. Between two calls, what the
//! ledger says the store's two parts hold, less what they held when the
//! store was made, is what the allocator holds more than then, to the
//! byte, while the store admits, replaces, shares and forgets.
//!
//! A step of forgetting takes 4,096 accounts alone, the oldest of a store
//! over its bound: the writer's loop takes one such step between two
//! events while the store is over 90 % of its bound.

use std::cell::RefCell;
use std::hint::black_box;
use std::rc::Rc;
use std::sync::Arc;

use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
use dad_source::{AccountWrite, BalanceWrite, SlotSeen, SlotStatus, WriteOrder};
use dad_store::{
    Class, Freed, Origin, Store, UnitId, Writer, BALANCES, DATA, ROWS, SHARDS, WAITING,
};
use dad_venue::{Address, Role};

use crate::ops::Op;

const OWNER: Address = Address::new_from_array([0xEE; 32]);

fn key(n: u64) -> Address {
    let mut k = [0u8; 32];
    k[..8].copy_from_slice(&n.to_le_bytes());
    k[31] = 0x11;
    Address::new_from_array(k)
}

fn write(key: Address, slot: u64, len: usize, byte: u8) -> AccountWrite {
    AccountWrite {
        key,
        owner: OWNER,
        lamports: 2_039_280,
        data: Arc::from(vec![byte; len]),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    }
}

fn slot(slot: u64) -> SlotSeen {
    SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    }
}

/// **A store whose state tier may hold `state` bytes**, of `shards`
/// shards, on the parts a router declares of it (its shards' first
/// structures a fixed part, made with it), for the rest of the process:
/// its writer and its ledger.
pub fn bounded(state: u64, shards: u32) -> (Writer<'static>, Arc<Ledger>) {
    let limit = Limit::from_bytes(GIB).expect("a limit");
    let waiting = WAITING as u64 * std::mem::size_of::<BalanceWrite>() as u64;
    let shards_bound = match SHARDS.bound {
        Bound::Bytes(bytes) => bytes,
        _ => 0,
    };
    let filler = PartSpec {
        name: "perf.filler",
        tier: Tier::Fixed,
        bound: Bound::Bytes(limit.budget() - state - waiting - shards_bound),
    };
    let parts = [ROWS, DATA, SHARDS, BALANCES, filler];
    let ledger = Arc::new(Ledger::new(Some(limit), &parts).expect("the parts").0);
    let store: &'static Store = Box::leak(Box::new(Store::new(ledger.clone(), &[OWNER], shards)));
    (store.writer().expect("the writer"), ledger)
}

/// What the store's two parts of `ledger` hold.
fn ledger_bytes(ledger: &Ledger) -> u64 {
    let report = ledger.report();
    ["store.rows", "store.data"]
        .iter()
        .filter_map(|name| report.part(name))
        .map(|part| part.bytes)
        .sum()
}

/// **What the allocator holds more for a store than when it was made, and
/// what its ledger says it holds more**, at each of `points` moments of a
/// mix of `calls` calls on a store of `shards` shards whose state tier
/// may hold 8 MiB: accounts alone and pools' accounts of 72 bytes to 16
/// KiB written and written again, far arrays, a mint pools share,
/// absences, sweeps after every event, every admission making room first.
/// What the allocator holds is what this thread allocated less what it
/// freed (`count::held`), exact whatever other threads do: the store is
/// made, written and read on this thread alone. Writes are dropped as
/// soon as they are put, so that what is alive of them is what the store
/// keeps.
pub fn accounted(calls: u64, shards: u32, points: u64) -> Vec<(u64, u64)> {
    let (mut w, ledger) = bounded(8 << 20, shards);
    let sizes = [72usize, 165, 300, 1_544, 4_096, 16_384];
    let mut seen = Vec::with_capacity(points as usize);
    let before = ledger_bytes(&ledger);
    let mut draw = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = move |n: u64| {
        draw ^= draw << 13;
        draw ^= draw >> 7;
        draw ^= draw << 17;
        draw % n
    };
    let mint = key(1 << 40);
    let mut held = 0i64;
    let each = (calls / points.max(1)).max(1);
    let mut call = 0u64;
    while call < calls {
        let ((), more) = crate::count::held(|| {
            for call in call..(call + each).min(calls) {
                let at = 1_000_000 + call / 4;
                if call % 4 == 0 {
                    w.slot(&slot(at));
                }
                let k = key(next(6_000));
                let len = sizes[next(sizes.len() as u64) as usize];
                match next(10) {
                    0 => {
                        let unit = UnitId(next(400) as u32);
                        let class = if next(4) == 0 { Class::Far } else { Class::Own };
                        w.want(k, unit, class);
                        if next(4) == 0 {
                            w.want(mint, unit, Class::Own);
                        }
                    }
                    1 => {
                        let mut absent = write(k, at, 0, 0);
                        absent.lamports = 0;
                        w.put_room(absent, Some(Role::Pool), Origin::Feed, &mut |_| {
                            Freed::NOTHING
                        });
                    }
                    2 => {
                        w.put_room(write(mint, at, 82, 3), None, Origin::Feed, &mut |_| {
                            Freed::NOTHING
                        });
                    }
                    n => {
                        let role = (n < 7).then_some(Role::Pool);
                        w.put_room(write(k, at, len, n as u8), role, Origin::Feed, &mut |_| {
                            Freed::NOTHING
                        });
                    }
                }
                w.sweep(4_096, &mut |_| Freed::NOTHING);
            }
        });
        call += each;
        held += more;
        let counted = ledger_bytes(&ledger) - before;
        seen.push((u64::try_from(held).unwrap_or(u64::MAX), counted));
    }
    seen
}

/// Adds the limit's operations.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    // A store of 64 MiB of accounts alone of 256 bytes, over its bound by
    // 4,096 accounts before each step.
    let (w, ledger) = bounded(64 << 20, 1_024);
    let w = Rc::new(RefCell::new(w));
    let mut n = 0u64;
    let mut fill = {
        let w = Rc::clone(&w);
        move |count: u64| {
            let mut w = w.borrow_mut();
            for _ in 0..count {
                n += 1;
                w.slot(&slot(1_000_000 + n / 16));
                w.put(
                    write(key(n), 1_000_000 + n / 16, 256, 1),
                    Some(Role::Pool),
                    Origin::Feed,
                );
            }
        }
    };
    fill(200_000);
    if w.borrow().store().held() <= bound_of(&ledger) {
        return Err("the store for a step of forgetting is not over its bound".to_string());
    }
    let step = Rc::clone(&w);
    ops.push(Op::fresh(
        "store.sweep.4096",
        "one step of forgetting: the 4,096 oldest accounts alone of a store over its bound",
        move |_| {
            fill(4_096);
            let w = Rc::clone(&step);
            Box::new(move |_| {
                let swept = w.borrow_mut().sweep(4_096, &mut |_| Freed::NOTHING);
                black_box(swept);
            })
        },
    ));
    let (mut w, _) = bounded(1 << 28, 16);
    w.slot(&slot(1_000));
    w.want(key(1), UnitId(7), Class::Own);
    let store: &'static Store = w.store();
    ops.push(Op::new(
        "store.used",
        "a quote served through a pool stamps it: one relaxed load",
        move |_| {
            black_box(store.used(black_box(UnitId(7))));
        },
    ));
    // A write with room made first, its data copied once by the feed, as
    // the writer's loop puts every write: over the account held where it
    // fits, and a new account into a full store of one shard, where the
    // admission forgets an account alone for it, at the head.
    let at = |key: Address| AccountWrite {
        key,
        owner: OWNER,
        lamports: 2_039_280,
        data: Arc::from(&[3u8; 165][..]),
        slot: 1_000,
        order: WriteOrder::UNKNOWN,
        cause: None,
    };
    let (mut w, _) = bounded(1 << 28, 16);
    w.slot(&slot(1_000));
    let held = key(1 << 41);
    w.put(at(held), Some(Role::Pool), Origin::Feed);
    ops.push(Op::new(
        "store.put_room.165",
        "a write of 165 bytes over the account held, room made first, where it fits",
        move |_| {
            black_box(
                w.put_room(at(held), Some(Role::Pool), Origin::Feed, &mut |_| {
                    Freed::NOTHING
                }),
            );
        },
    ));
    let (mut w, ledger) = bounded(1 << 20, 1);
    w.slot(&slot(1_000));
    let mut next = 1 << 42;
    while w.store().held() <= bound_of(&ledger) {
        next += 1;
        w.put(at(key(next)), Some(Role::Pool), Origin::Feed);
    }
    ops.push(Op::new(
        "store.put_room.full",
        "a new account of 165 bytes into a full store, room made first: one account alone forgotten",
        move |_| {
            next += 1;
            let put = w.put_room(at(key(next)), Some(Role::Pool), Origin::Feed, &mut |_| Freed::NOTHING);
            black_box(put);
        },
    ));
    Ok(())
}

/// The state tier's bound of `ledger`.
fn bound_of(ledger: &Ledger) -> u64 {
    ledger
        .part("store.rows")
        .map_or(u64::MAX, |part| ledger.bound(part))
}
