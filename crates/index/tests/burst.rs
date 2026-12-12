//! **A read that comes back into a lock does not stop the router.** A
//! reader that held a lock while a module read through it, and took it
//! again, would stop every reader as soon as a writer waited for it.
//!
//! Here sixteen readers, each holding two pools' states at once as a
//! route of two steps does and quoting through both, run beside a writer
//! that publishes at ten times the feed's rate (30,000 writes a second
//! asked: two vaults a transaction, each transaction its boundary), for a
//! second and a half and until the writer has written 2,000: every reader
//! goes on and comes back, and a reader waits for nothing. A state is
//! loaded from its cell with no lock, and its quote reads the accounts
//! the state holds; a debug build of the store panics on a thread that
//! takes a lock while it holds one.
//!
//! A wait is counted, not timed: how long a reader waits on a lock is as
//! long as the machine leaves its holder off a core. A thread that waits
//! goes to sleep, which the kernel counts (`voluntary_ctxt_switches` of
//! `/proc/thread-self/status`); one that is only kept from a core does
//! not. The median reader sleeps less than once in 50 of the writer's
//! boundaries: a few sleeps of a thread are the machine's (its
//! allocator's, its pages'), and a reader at a lock of the writer's
//! sleeps about once a boundary. Red with a lock held across
//! the module's call, taken again by the reader that holds it while the
//! writer waits (the readers and the writer stop for good); and with the
//! readers waiting at a gate the writer shuts while it publishes a
//! boundary, which the 50 ms of a shared stop this held before let
//! through on a quiet machine. Linux alone counts a thread's sleeps
//! there: elsewhere the count is not read, and the rest is held as here.

#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_budget::Ledger;
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, Store, WriteOrder, Writer};
use dad_search::market::{Edges, Market, Pinned, PoolId};
use dad_store::Origin;
use dad_testkit::accounts::{address, token_account, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::KIT_VAULTS;
use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{Account, Accounts, Address, Held, Mode, Query, Registry, Venue, Walk};

/// The readers.
const READERS: usize = 16;
/// The writes a second asked of the writer.
const RATE: u64 = 30_000;
/// The writes the burst lasts for at least, however slowly the machine
/// runs the writer.
const WRITES_LEAST: u64 = 2_000;
/// The boundaries of the writer's for each time the median reader may
/// sleep.
const BOUNDARIES_A_SLEEP: u64 = 50;
/// How long a reader or the writer may stop before the test gives up on
/// it: one that waits for good never comes back.
const GIVE_UP: Duration = Duration::from_secs(30);

/// How many times the thread that calls it has gone to sleep, as the
/// kernel counts it: Linux's alone says, elsewhere nothing is counted.
#[cfg(target_os = "linux")]
fn sleeps() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/thread-self/status").expect("the thread's status");
    let n = status
        .lines()
        .find_map(|l| l.strip_prefix("voluntary_ctxt_switches:"))
        .and_then(|n| n.trim().parse().ok())
        .expect("its voluntary switches");
    Some(n)
}

/// Elsewhere the kernel's count is not read: the readers are held to
/// going on and coming back, the median's sleeps on Linux only.
#[cfg(not(target_os = "linux"))]
fn sleeps() -> Option<u64> {
    None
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

/// Writes `writes` as one transaction at `slot`, then its boundary.
fn transaction(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    writes: &[(Address, Account)],
    slot: u64,
) {
    for (key, account) in writes {
        let write = write(*key, account, slot);
        let role = f.role(&write);
        let put = w.put(write.clone(), role, Origin::Feed);
        f.written(w, &put, &write);
    }
    f.boundary(w);
}

#[test]
fn sixteen_readers_beside_a_writer_at_ten_times_the_feed_never_stop() {
    let registry = Arc::new(Registry::new([&KIT_VAULTS as &'static dyn Venue]).unwrap());
    let mut specs = dad_store::PARTS.to_vec();
    specs.extend(dad_index::PARTS);
    let ledger = Arc::new(Ledger::new(None, &specs).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 16));
    let index = Index::new(
        registry,
        store.clone(),
        ledger,
        dir,
        &IndexSettings::default(),
    );
    let mut f = index.follower().unwrap();
    // Sixteen coins, two pools each to one quote mint.
    let quote = address("burst quote mint");
    let mut chain = Chain::new();
    let pools: Vec<VaultsSpec> = (0..32)
        .map(|n| {
            let spec = VaultsSpec::new(
                address(&format!("burst pool {n}")),
                address(&format!("burst coin {}", n / 2)),
                quote,
                [1_000_000_000_000, 1_000_000_000_000 + n],
            );
            spec.put(&mut chain);
            spec
        })
        .collect();
    let keys: Vec<(Address, Account)> = pools
        .iter()
        .flat_map(|spec| {
            let s = spec.state;
            [spec.key, s.base, s.quote, s.base_vault, s.quote_vault]
        })
        .filter_map(|k| match Accounts::get(&chain, &k) {
            Held::Present(a) => Some((k, a)),
            _ => None,
        })
        .collect();
    let stop = Arc::new(AtomicBool::new(false));
    let progress: Arc<Vec<AtomicU64>> = Arc::new((0..READERS).map(|_| AtomicU64::new(0)).collect());
    let written = Arc::new(AtomicU64::new(0));
    // The writer, on its own thread, with the store's writer.
    let writer = {
        let (store, stop, written) = (store.clone(), stop.clone(), written.clone());
        let pools = pools.clone();
        std::thread::spawn(move || {
            let mut w = store.writer().unwrap();
            w.slot(&SlotSeen {
                slot: 1,
                parent: None,
                status: SlotStatus::Processed,
            });
            transaction(&mut w, &mut f, &keys, 1);
            let started = Instant::now();
            let mut n: u64 = 0;
            while !stop.load(Ordering::Relaxed) {
                let due = started + Duration::from_secs_f64((2 * n) as f64 / RATE as f64);
                while Instant::now() < due {
                    std::hint::spin_loop();
                }
                let spec = &pools[(n as usize) % pools.len()];
                let s = spec.state;
                let amount = 1_000_000_000_000 + n % 1_000;
                let slot = 2 + n / 400;
                if n.is_multiple_of(400) {
                    w.slot(&SlotSeen {
                        slot,
                        parent: None,
                        status: SlotStatus::Processed,
                    });
                }
                let writes = [
                    (
                        s.base_vault,
                        token_account(&s.base, &spec.key, amount, &TOKEN_PROGRAM),
                    ),
                    (
                        s.quote_vault,
                        token_account(&s.quote, &spec.key, amount, &TOKEN_PROGRAM),
                    ),
                ];
                transaction(&mut w, &mut f, &writes, slot);
                n += 1;
                written.store(2 * n, Ordering::Relaxed);
            }
            2 * n
        })
    };
    // Wait for the pools to be published.
    let iq = loop {
        if let Some(iq) = index.mint(&quote) {
            if index.edges(iq, &mut Edges::new()) == 32 {
                break iq;
            }
        }
        std::thread::yield_now();
    };
    let mut edges = Edges::new();
    index.edges(iq, &mut edges);
    let ids: Arc<Vec<(PoolId, Address)>> = Arc::new(
        edges
            .iter()
            .map(|e| (e.pool, index.mint_info(e.other).key))
            .collect(),
    );
    let (told, back) = std::sync::mpsc::channel();
    let readers: Vec<_> = (0..READERS)
        .map(|r| {
            let (index, stop, progress, ids, told) = (
                index.clone(),
                stop.clone(),
                progress.clone(),
                ids.clone(),
                told.clone(),
            );
            std::thread::spawn(move || {
                let slept = sleeps();
                let mut at = r;
                while !stop.load(Ordering::Relaxed) {
                    // Two states held at once, a quote through each.
                    let (a, b) = (ids[at % ids.len()], ids[(at + 1) % ids.len()]);
                    let (Some(pa), Some(pb)) = (index.pool(a.0), index.pool(b.0)) else {
                        panic!("a pool listed has no state");
                    };
                    for (pin, coin) in [(&pa, a.1), (&pb, b.1)] {
                        let held = pin.held();
                        let q = held.pool.quote(&Query {
                            accounts: held.accounts,
                            clock: &dad_testkit::CLOCK,
                            input: coin,
                            amount: 1_000,
                            mode: Mode::ExactIn,
                            walk: Walk::WIDEST,
                        });
                        assert!(q.is_ok(), "{q:?}");
                    }
                    drop((pa, pb));
                    progress[r].fetch_add(1, Ordering::Relaxed);
                    at += 3;
                }
                let _ = told.send((r, sleeps().zip(slept).map(|(now, then)| now - then)));
            })
        })
        .collect();
    // A second and a half, and until the writer has written its least and
    // every reader has read: as long as the machine takes to run them.
    let started = Instant::now();
    let mut seen = (0, Instant::now());
    loop {
        let wrote = written.load(Ordering::Relaxed);
        let read = progress.iter().all(|p| p.load(Ordering::Relaxed) > 0);
        if started.elapsed() >= Duration::from_millis(1_500) && wrote >= WRITES_LEAST && read {
            break;
        }
        if wrote != seen.0 {
            seen = (wrote, Instant::now());
        }
        assert!(
            seen.1.elapsed() < GIVE_UP,
            "the writer stopped at {wrote} writes"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    stop.store(true, Ordering::Relaxed);
    let mut slept = vec![None; READERS];
    for _ in 0..READERS {
        let (r, n) = back
            .recv_timeout(GIVE_UP)
            .expect("the readers stopped: one never came back");
        slept[r] = n;
    }
    for r in readers {
        r.join().unwrap();
    }
    let writes = writer.join().unwrap();
    assert!(writes >= WRITES_LEAST, "the writer wrote {writes}");
    assert!(
        progress.iter().all(|p| p.load(Ordering::Relaxed) > 0),
        "every reader went on"
    );
    // Most readers' sleeps are the router's; one reader's, not. Counted
    // where the kernel counts them.
    let Some(mut sorted) = slept.into_iter().collect::<Option<Vec<u64>>>() else {
        return;
    };
    let boundaries = writes / 2;
    sorted.sort();
    assert!(
        sorted[READERS / 2] * BOUNDARIES_A_SLEEP < boundaries,
        "the readers waited: {sorted:?} (the times each went to sleep, in \
         {boundaries} boundaries of the writer's)"
    );
}
