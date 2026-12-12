//! **The store**: what an account's write costs as it comes in
//! (`dad_store::Writer::put`), a token balance (`Writer::put_balance`), a
//! read (`Store::get`), a unit wanting a row again (`Writer::want`) and
//! wanting one for the first time while the ring of balances that wait
//! is full of others'; and what a row costs in memory ([`row_bytes`]).
//!
//! A write's data is copied once, by the feed, into the `Arc<[u8]>` the
//! store keeps: a write measured here is that copy and the put, one
//! allocation of the data's size and nothing else. A balance copies the
//! account it changes, once. A read hands out the account's data by a
//! reference count, and allocates nothing.
//!
//! A row is 88 bytes in a chunk of 64 that never moves, plus its place in
//! its shard's table of keys, 8 bytes a slot at 7/16 to 7/8 full, plus the
//! chunk not yet full and the list of chunks: [`row_bytes`] counts them
//! all against the allocator, to the byte.

use std::cell::RefCell;
use std::hint::black_box;
use std::rc::Rc;
use std::sync::Arc;

use dad_budget::Ledger;
use dad_source::{AccountWrite, BalanceWrite, WriteOrder};
use dad_store::{Class, Origin, Store, UnitId, Writer, BALANCES, PARTS, WAITING};
use dad_venue::{Address, Role};

use crate::ops::Op;

fn key(n: u64) -> Address {
    let mut k = [0u8; 32];
    k[..8].copy_from_slice(&n.to_le_bytes());
    k[31] = 0x5a;
    Address::new_from_array(k)
}

const OWNER: Address = Address::new_from_array([0xEE; 32]);

/// A store of no limit, of `shards` shards, on the parts a router
/// declares of it (its shards' first structures a fixed part, made with
/// it), and its writer, for the rest of the process: an operation is
/// called for as long as it is measured.
pub fn store(shards: u32) -> Writer<'static> {
    let mut parts = PARTS.to_vec();
    parts.push(BALANCES);
    let ledger = Arc::new(Ledger::new(None, &parts).expect("the store's parts").0);
    let store: &'static Store = Box::leak(Box::new(Store::new(ledger, &[OWNER], shards)));
    store.writer().expect("the writer")
}

fn write(key: Address, slot: u64, data: &[u8]) -> AccountWrite {
    AccountWrite {
        key,
        owner: OWNER,
        lamports: 2_039_280,
        data: Arc::from(data),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    }
}

/// The account sizes a write is measured at: a token account and a
/// pool's.
pub const ACCOUNT_SIZES: [usize; 2] = [165, 1_544];

/// **What `n` rows awaiting their bytes hold from the allocator**, in a
/// store of `shards` shards: the bytes this thread left allocated while
/// it wanted them (`count::held`: what it allocated less what it freed,
/// whatever other threads do meanwhile), what the store says its rows and
/// keys hold ([`Store::row_bytes`]) after less before, and what its
/// shards' first structures took, made with the store before.
/// `halfway` is called on this thread when half the rows are wanted.
pub fn row_bytes(n: u64, shards: u32, halfway: &mut dyn FnMut()) -> (u64, u64, u64) {
    let mut w = store(shards);
    let before = w.store().row_bytes();
    let ((), held) = crate::count::held(|| {
        for k in 0..n {
            if k == n / 2 {
                halfway();
            }
            w.want(key(k), UnitId::NONE, Class::Own);
        }
    });
    let held = u64::try_from(held).unwrap_or(u64::MAX);
    (held, w.store().row_bytes() - before, before)
}

/// Adds the store's operations.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    for len in ACCOUNT_SIZES {
        let mut w = store(16);
        let data = vec![7u8; len];
        let held = key(1);
        if !w
            .put(write(held, 1, &data), Some(Role::Pool), Origin::Feed)
            .changed()
        {
            return Err("the account is not held".to_string());
        }
        let mut slot = 1;
        ops.push(Op::new(
            format!("store.put.{len}"),
            format!("a write of {len} bytes over the account held, its data copied once"),
            move |_| {
                slot += 1;
                black_box(w.put(write(held, slot, &data), Some(Role::Pool), Origin::Feed));
            },
        ));
    }
    let mut w = store(16);
    let vault = key(2);
    w.want(vault, UnitId(1), Class::Own);
    w.put(write(vault, 1, &[3; 165]), None, Origin::Feed);
    let mut slot = 1;
    ops.push(Op::new(
        "store.put_balance",
        "a token balance into a vault held, its 165 bytes copied once",
        move |_| {
            slot += 1;
            black_box(w.put_balance(&BalanceWrite {
                account: vault,
                mint: OWNER,
                wallet: OWNER,
                token_program: OWNER,
                amount: slot,
                before: Some(slot - 1),
                slot,
                tx_index: 0,
            }));
        },
    ));
    let mut w = store(16);
    let held = key(3);
    w.put(write(held, 1, &[5; 165]), Some(Role::Pool), Origin::Feed);
    let reader: &'static Store = w.store();
    ops.push(Op::new(
        "store.get",
        "a read of an account held: its data by a reference count",
        move |_| {
            black_box(reader.get(black_box(&held)));
        },
    ));
    ops.push(Op::new(
        "store.want",
        "a unit wants a row it has again",
        move |_| {
            black_box(w.want(held, UnitId(1), Class::Own));
        },
    ));
    // The ring full of balances for accounts nobody wants, as while the
    // feed runs; each call wants a venue's account for the first time,
    // its row made beforehand.
    let mut w = store(16);
    for n in 0..WAITING as u64 {
        w.put_balance(&BalanceWrite {
            account: key(1 << 40 | n),
            mint: OWNER,
            wallet: OWNER,
            token_program: OWNER,
            amount: n,
            before: None,
            slot: 1,
            tx_index: 0,
        });
    }
    let w = Rc::new(RefCell::new(w));
    let mut next = 1 << 50;
    ops.push(Op::fresh(
        "store.want.first",
        format!(
            "a unit wants a venue's account for the first time, {WAITING} others' balances waiting"
        ),
        move |_| {
            next += 1;
            let first = key(next);
            let mut absent = write(first, 1, &[]);
            absent.lamports = 0;
            w.borrow_mut().put(absent, Some(Role::Pool), Origin::Feed);
            let w = Rc::clone(&w);
            Box::new(move |_| {
                black_box(w.borrow_mut().want(first, UnitId(1), Class::Own));
            })
        },
    ));
    Ok(())
}
