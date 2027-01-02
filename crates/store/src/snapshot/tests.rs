//! The snapshot's proofs: on made-up stores and files, each a defect of
//! a router that saved its tables and the rule that keeps it out.

use std::collections::BTreeSet;
use std::io::{self, Cursor};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
use dad_source::{AccountWrite, BalanceWrite, Gap, GapCause, WriteOrder};
use dad_token::address::CLOCK_SYSVAR;
use dad_venue::{Address, Role};

use super::format::{Block, Footer, BLOCK_HEADER, END, FOOTER, HEADER};
use super::load::read;
use super::save::{write, Out};
use super::*;
use crate::api::kit::{key, slot, store, write as account, OWNER};
use crate::histogram::bucket_of;
use crate::row::Flags;
use crate::sweep::has_room;
use crate::{
    Class, Evicted, Freed, Got, Origin, Put, Store, UnitId, Writer, BALANCES, DATA, ROWS, WAITING,
};

const REGISTRY: [u8; 32] = [0x42; 32];
/// The chain's genesis hash the tests' routers follow.
const CHAIN: [u8; 32] = [0x11; 32];

/// What the tests' files are written and loaded with.
fn fp() -> [u8; 32] {
    fingerprint(&REGISTRY, &CHAIN)
}

/// An account's address, from a number.
fn acct(n: u32) -> Address {
    let mut k = [0x5a; 32];
    k[..4].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(k)
}

/// A store of 4 shards whose state tier may hold `state` bytes, and its
/// ledger.
fn bounded(state: u64) -> (Store, Arc<Ledger>) {
    let limit = Limit::from_bytes(GIB).unwrap();
    let waiting = WAITING as u64 * size_of::<BalanceWrite>() as u64;
    let filler = PartSpec {
        name: "test.filler",
        tier: Tier::Fixed,
        bound: Bound::Bytes(limit.budget() - state - waiting),
    };
    let parts = [ROWS, DATA, BALANCES, filler];
    let ledger = Arc::new(Ledger::new(Some(limit), &parts).unwrap().0);
    (Store::new(ledger.clone(), &[OWNER], 4), ledger)
}

fn bound(ledger: &Ledger) -> u64 {
    ledger.bound(ledger.part("store.rows").unwrap())
}

/// `key` at `slot`, `len` bytes, a venue's, put with room made first and
/// then a sweep, as the writer's loop does; what went, into `gone`.
fn feed(w: &mut Writer<'_>, key: Address, at: u64, len: usize, gone: &mut Vec<Evicted>) -> Put {
    let put = w.put_room(
        account(key, at, &vec![7; len]),
        Some(Role::Pool),
        Origin::Feed,
        &mut |v| {
            gone.push(v);
            Freed::NOTHING
        },
    );
    w.sweep(4_096, &mut |v| {
        gone.push(v);
        Freed::NOTHING
    });
    put
}

/// Bytes as a disk takes them, until `room`, then full.
struct Mem {
    bytes: Vec<u8>,
    room: usize,
}

impl Mem {
    fn new() -> Mem {
        Mem {
            bytes: Vec::new(),
            room: usize::MAX,
        }
    }
}

impl Out for Mem {
    fn put(&mut self, b: &[u8]) -> io::Result<()> {
        let fits = self.room.saturating_sub(self.bytes.len());
        if b.len() > fits {
            self.bytes.extend_from_slice(&b[..fits]);
            return Err(io::ErrorKind::StorageFull.into());
        }
        self.bytes.extend_from_slice(b);
        Ok(())
    }

    fn cut(&mut self, len: u64) -> io::Result<()> {
        self.bytes.truncate(len as usize);
        Ok(())
    }
}

fn asked(max_bytes: Option<u64>) -> Save<'static> {
    Save {
        path: Path::new("unused"),
        max_bytes,
        registry: REGISTRY,
        chain: CHAIN,
        unix_s: 1,
    }
}

/// The snapshot of `store` and `pools`, in blocks of `block` bytes.
fn saved(store: &Store, pools: &[Pool], max: Option<u64>, block: usize) -> (Saved, Vec<u8>) {
    let mut out = Mem::new();
    let saved = write(
        store,
        &mut pools.iter().cloned(),
        &asked(max),
        block,
        &mut out,
    )
    .unwrap();
    assert_eq!(saved.bytes, out.bytes.len() as u64);
    (saved, out.bytes)
}

/// `bytes` loaded by `w`; the pools it handed on.
fn loaded(w: &mut Writer<'_>, bytes: &[u8]) -> (Loaded, Vec<Pool>) {
    let mut pools = Vec::new();
    let l = read(w, Cursor::new(bytes), &fp(), &mut |p| pools.push(p));
    (l, pools)
}

/// Each block of a file, its place and length (header with it), and its
/// header; then where the footer is.
fn blocks(bytes: &[u8]) -> (Vec<(usize, usize, Block)>, usize) {
    let (mut at, mut out) = (HEADER, Vec::new());
    while bytes[at..at + 4] != END {
        let mut h = [0u8; BLOCK_HEADER];
        h.copy_from_slice(&bytes[at..at + BLOCK_HEADER]);
        let b = Block::read(&h);
        let len = BLOCK_HEADER + b.stored as usize;
        out.push((at, len, b));
        at += len;
    }
    (out, at)
}

fn footer_of(bytes: &[u8]) -> Footer {
    let mut f = [0u8; FOOTER];
    f.copy_from_slice(&bytes[bytes.len() - FOOTER..]);
    Footer::read(&f).unwrap()
}

/// The keys of the accounts of the file's blocks, block by block.
fn keys_by_block(bytes: &[u8]) -> Vec<Vec<Address>> {
    let (list, _) = blocks(bytes);
    list.iter()
        .map(|(at, len, b)| {
            format::Records::new(b.kind, &bytes[at + BLOCK_HEADER..at + len])
                .filter_map(|r| match r {
                    format::Record::Account { key, .. } => Some(key),
                    _ => None,
                })
                .collect()
        })
        .collect()
}

/// What a read answers, but the row's number, which is each store's own.
fn seen(got: Got) -> (Option<dad_venue::Account>, Option<u64>) {
    match got {
        Got::Present(account, slot, _) => (Some(account), Some(slot)),
        Got::Absent(slot) => (None, Some(slot)),
        Got::NotHeld => (None, None),
    }
}

/// Whether the row of `key` is flagged wanted.
fn wanted(store: &Store, key: &Address) -> bool {
    let (s, tag) = store.locate(key);
    let shard = store.shards[s as usize].read();
    shard
        .find(tag, key)
        .and_then(|f| shard.row(f.place))
        .is_some_and(|r| r.flags.has(Flags::WANTED))
}

/// A folder of its own for a test, beside the test's binary.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join("dad-store-snapshot")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// **Nothing is lost between a save and a load, the lamports
/// among it.** Accounts of every length and of two owners, each of its
/// own lamports and slot, an absence, and a wanted account no venue
/// claims come back as they were, the wanted one still wanted; the
/// pools come back in their order; a balance's image, a row awaiting
/// bytes and the watched `Clock` are not saved. Through the files, as a
/// router saves and loads. Red: the lamports left out of a record (each
/// account loads with one lamport).
#[test]
fn every_field_and_the_lamports_come_back() {
    let dir = folder("every-field");
    let path = dir.join("snapshot");
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    w.slot(&slot(50_000));
    let other = Address::new_from_array([0xCD; 32]);
    for n in 1..=40u8 {
        let len = [0usize, 1, 165, 5_000][usize::from(n % 4)];
        let put = w.put(
            AccountWrite {
                key: key(n),
                owner: if n % 3 == 0 { other } else { OWNER },
                lamports: 1_000_003 * u64::from(n),
                data: vec![n; len].into(),
                slot: 40_000 + u64::from(n) * 97,
                order: WriteOrder::UNKNOWN,
                cause: None,
            },
            Some(Role::Pool),
            Origin::Feed,
        );
        assert!(matches!(put, Put::New(_)));
    }
    // An absence, a wanted vault no venue claims, an image, one awaiting.
    let (gone, vault, image, waits) = (key(101), key(102), key(103), key(104));
    for k in [gone, vault, image, waits] {
        w.want(k, UnitId(7), Class::Own);
    }
    w.absent(&gone, 49_000);
    w.put(account(vault, 49_500, &[9; 165]), None, Origin::Read);
    w.put_balance(&BalanceWrite {
        account: image,
        mint: key(1),
        wallet: key(2),
        token_program: OWNER,
        amount: 5,
        before: Some(4),
        slot: 49_900,
        tx_index: 0,
    });
    assert!(a.partial(&image));
    let mut clock = vec![0u8; 40];
    clock[..8].copy_from_slice(&49_990u64.to_le_bytes());
    w.put(account(CLOCK_SYSVAR, 49_990, &clock), None, Origin::Feed);
    assert!(a.clock().is_some());
    w.settled(49_950);
    let pools = vec![
        Pool::Open {
            address: key(201),
            venue: 13,
            mint: key(202),
            freshness: 49_000,
        },
        Pool::Stopped {
            address: key(203),
            slot: 48_000,
            bytes: Arc::from(&[1u8, 2, 3][..]),
        },
        Pool::Open {
            address: key(204),
            venue: 14,
            mint: key(205),
            freshness: 47_000,
        },
    ];
    let s = save(
        &a,
        &mut pools.iter().cloned(),
        &Save {
            path: &path,
            max_bytes: None,
            registry: REGISTRY,
            chain: CHAIN,
            unix_s: 7,
        },
    )
    .unwrap();
    assert_eq!(
        (s.kept, s.accounts, s.pools, s.left_out, s.ended),
        (Kept::Current, 42, 3, Left::default(), None)
    );

    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let mut back = Vec::new();
    let l = load(
        &mut v,
        &Load {
            path: &path,
            registry: REGISTRY,
            chain: CHAIN,
        },
        &mut |p| back.push(p),
    );
    assert_eq!(
        (l.outcome, l.source, l.accounts, l.pools, l.settled, l.unix_s),
        (
            Outcome::Whole,
            Some(Source::Current),
            42,
            3,
            Some(49_950),
            Some(7)
        )
    );
    assert_eq!(back, pools);
    for n in (1..=40u8).chain([101, 102]) {
        assert_eq!(seen(b.get(&key(n))), seen(a.get(&key(n))), "account {n}");
        assert_ne!(b.get(&key(n)), Got::NotHeld, "account {n}");
    }
    assert!(wanted(&b, &vault) && !wanted(&b, &key(1)));
    assert_eq!(b.get(&image), Got::NotHeld, "an image is not saved");
    assert_eq!(b.get(&waits), Got::NotHeld);
    assert_eq!(b.get(&CLOCK_SYSVAR), Got::NotHeld, "a watched input is not");
    assert_eq!(b.clock(), None);
    assert_eq!(b.head(), 0, "the head is never the file's");
}

/// **Only an absence a unit holds is saved**: an open pool's, which its
/// quote reads, comes back; where a coin's pools could be and are not, which
/// a request read and no unit holds, is held while the router runs and is not
/// in the file, neither written nor counted as left out. Red: every absence
/// saved (the three come back).
#[test]
fn an_absence_no_unit_holds_is_not_saved() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    w.slot(&slot(50_000));
    let (pools, looked_for, looked_too) = (key(1), key(2), key(3));
    w.want(pools, UnitId(7), Class::Own);
    for k in [pools, looked_for, looked_too] {
        // A read wants its row, in no unit.
        w.want(k, UnitId::NONE, Class::Own);
        w.absent(&k, 49_000);
        assert_eq!(seen(a.get(&k)), (None, Some(49_000)));
    }
    let (s, bytes) = saved(&a, &[], None, BLOCK);
    assert_eq!((s.accounts, s.left_out), (1, Left::default()));

    let (b, _) = store();
    let mut v = b.writer().unwrap();
    loaded(&mut v, &bytes);
    assert_eq!(seen(b.get(&pools)), (None, Some(49_000)));
    assert!(b.unverified(49_000), "below the hole a restart is");
    for k in [looked_for, looked_too] {
        assert_eq!(b.get(&k), Got::NotHeld);
    }
}

/// **A snapshot written at the bound and loaded again admits a
/// new pool.** A store fed past its bound, saved, is loaded into a store
/// of the same bound and into one of half of it: each takes accounts
/// while it has room and stops under 90 %, the accounts it took of bands
/// as fresh as or fresher than those it left, every one counted; then a
/// new pool is admitted at once, the store under its bound, nothing
/// refused. Nothing of the store's size comes from the file. Red: every
/// record put whatever the room.
#[test]
fn a_snapshot_written_at_the_bound_and_loaded_again_admits_a_new_pool() {
    let (a, ledger) = bounded(1 << 20);
    let mut w = a.writer().unwrap();
    let mut gone = Vec::new();
    let base = 1_000_000u64;
    for n in 0..1_000u32 {
        let at = base + 300 * u64::from(n);
        w.slot(&slot(at));
        assert!(matches!(
            feed(&mut w, acct(n), at, 4_000, &mut gone),
            Put::New(_)
        ));
    }
    let head = a.head();
    assert!(!gone.is_empty() && a.held() <= bound(&ledger));
    let (s, bytes) = saved(&a, &[], None, BLOCK);
    assert!(s.accounts > 150, "{}", s.accounts);
    let band = |slot: u64| BANDS.iter().position(|b| head - slot < *b).unwrap_or(3);
    for state in [1 << 20, 1 << 19] {
        let (b, ledger) = bounded(state);
        let mut v = b.writer().unwrap();
        let (l, _) = loaded(&mut v, &bytes);
        assert_eq!(l.outcome, Outcome::Whole);
        assert_eq!(l.accounts + l.no_room.records, s.accounts);
        assert!(
            has_room(b.held(), bound(&ledger)),
            "{} of {}",
            b.held(),
            bound(&ledger)
        );
        let (mut took, mut left) = (Vec::new(), Vec::new());
        for n in 0..1_000u32 {
            match (a.get(&acct(n)), b.get(&acct(n))) {
                (Got::Present(_, slot, _), Got::Present(..)) => took.push(band(slot)),
                (Got::Present(_, slot, _), _) => left.push(band(slot)),
                _ => {}
            }
        }
        assert_eq!(took.len() as u64, l.accounts);
        assert!(
            took.iter().max() <= left.iter().min().or(Some(&3)),
            "the freshest bands first: {took:?} {left:?}"
        );
        if state < 1 << 20 {
            assert!(l.no_room.records > 0);
        }
        v.slot(&slot(head + 10));
        let mut gone = Vec::new();
        let put = feed(&mut v, acct(5_000), head + 10, 4_000, &mut gone);
        assert!(matches!(put, Put::New(_)), "{put:?}");
        assert!(b.held() <= bound(&ledger));
        assert_eq!(b.counts().refused, 0);
        assert_eq!(ledger.report().refusing().count(), 0);
    }
}

/// **A header that lies is not believed, and sizes nothing**: a block
/// that says it holds four gigabytes, or one record more than it does
/// (its CRC made to match), and a footer that counts more than the file
/// holds, each end the load where they are, what is before them loaded,
/// and the store admits after. Red: a count that is not the block's
/// believed.
#[test]
fn a_lying_header_loads_what_is_before_it() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    for n in 0..60u32 {
        w.put(
            account(acct(n), 10 + u64::from(n), &[3; 100]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let (_, bytes) = saved(&a, &[], None, 2_000);
    let (list, end) = blocks(&bytes);
    assert!(list.len() >= 3);
    let first = u64::from(list[0].2.records);
    let lie = |bytes: &mut Vec<u8>, f: &dyn Fn(&mut Block)| {
        let (at, len, mut b) = list[1];
        f(&mut b);
        b.crc32c = b.crc_of(&bytes[at + BLOCK_HEADER..at + len]);
        bytes[at..at + BLOCK_HEADER].copy_from_slice(&b.bytes());
    };
    let huge = |b: &mut Block| {
        b.raw = u32::MAX;
        b.stored = u32::MAX;
        b.records = u32::MAX;
    };
    let more = |b: &mut Block| b.records += 1;
    for f in [&huge as &dyn Fn(&mut Block), &more] {
        let mut lying = bytes.clone();
        lie(&mut lying, f);
        let (b, _) = store();
        let mut v = b.writer().unwrap();
        let (l, _) = loaded(&mut v, &lying);
        assert_eq!((l.outcome, l.blocks, l.accounts), (Outcome::Bad, 1, first));
        let put = v.put(
            account(acct(999), 100, &[1; 10]),
            Some(Role::Pool),
            Origin::Feed,
        );
        assert!(matches!(put, Put::New(_)));
    }
    let mut lying = bytes;
    lying[end + 8..end + 16].copy_from_slice(&u64::MAX.to_le_bytes());
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let (l, _) = loaded(&mut v, &lying);
    assert_eq!((l.outcome, l.accounts), (Outcome::Bad, 60));
}

/// **A bounded save says what it left out**: written at bounds of about
/// a third of what the store holds, each file is within its bound and
/// as full as it can be (one more record would not have fit), holds the
/// freshest bands whole before any of an older one, and its footer, the
/// save and the load each say how many records and bytes were left out:
/// with what was written, every account held. Red: the bound read
/// without the footer's bytes (a file over its bound).
#[test]
fn a_bounded_save_says_what_it_left_out() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    let head = 1_000_000u64;
    w.slot(&slot(head));
    for n in 0..400u32 {
        let at = head - 1_000 * u64::from(n);
        w.put(
            account(acct(n), at, &[5; 700]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let (whole, all) = saved(&a, &[], None, 8_192);
    let record = (format::ACCOUNT_FIXED + 700) as u64;
    for k in 0..24 {
        let max = all.len() as u64 / 3 + k * 37;
        let (s, bytes) = saved(&a, &[], Some(max), 8_192);
        let len = bytes.len() as u64;
        assert!(len <= max, "{len} over {max}");
        assert!(len + record + BLOCK_HEADER as u64 > max, "{len} of {max}");
        assert_eq!(s.ended, Some(Ended::Bound));
        assert_eq!(s.accounts + s.left_out.records, whole.accounts);
        assert_eq!(s.left_out.bytes, (whole.accounts - s.accounts) * record);
        let f = footer_of(&bytes);
        assert_eq!(
            (f.left_records, f.left_bytes, f.records),
            (s.left_out.records, s.left_out.bytes, s.accounts)
        );
        let written: BTreeSet<Address> = keys_by_block(&bytes).into_iter().flatten().collect();
        let band = |n: u32| {
            BANDS
                .iter()
                .position(|b| 1_000 * u64::from(n) < *b)
                .unwrap_or(3)
        };
        let kept = (0..400)
            .filter(|n| written.contains(&acct(*n)))
            .map(band)
            .max();
        let lost = (0..400)
            .filter(|n| !written.contains(&acct(*n)))
            .map(band)
            .min();
        assert!(kept <= lost, "{kept:?} {lost:?}");
        assert_eq!(f.least_kept, s.least_kept);
        let (b, _) = store();
        let mut v = b.writer().unwrap();
        let (l, _) = loaded(&mut v, &bytes);
        assert_eq!(
            (l.outcome, l.accounts, l.left_out),
            (Outcome::Whole, s.accounts, Some(s.left_out))
        );
    }
}

/// **A bounded save keeps the freshest as the store forgets by them**:
/// a pool whose two accounts were written long ago (a day
/// and more) and quoted at the head is fresher than a noisy account
/// written five times an hour ago and another nobody reads; at a bound
/// that holds two of the four, the file keeps the pool's. Red: the bands
/// read by the write slot alone (the file keeps the noisy two).
#[test]
fn a_bounded_save_keeps_a_pool_quoted_lately_over_a_noisy_account() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    let pool = UnitId(1);
    for k in [acct(1), acct(2)] {
        w.want(k, pool, Class::Own);
        w.put(account(k, 10_000, &vec![1; 64 << 10]), None, Origin::Feed);
    }
    for at in [70_000, 72_000, 74_000, 76_000, 80_000] {
        w.put(
            account(acct(3), at, &vec![3; 64 << 10]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    w.put(
        account(acct(4), 85_000, &vec![4; 64 << 10]),
        Some(Role::Pool),
        Origin::Feed,
    );
    w.slot(&slot(100_000));
    assert!(a.used(pool), "a quote through the pool at the head");
    let record = (format::ACCOUNT_FIXED + (64 << 10)) as u64;
    let max = (HEADER + 2 * BLOCK_HEADER + FOOTER) as u64 + 2 * record + 100;
    let (s, bytes) = saved(&a, &[], Some(max), BLOCK);
    assert_eq!((s.accounts, s.left_out.records), (2, 2));
    let written: BTreeSet<Address> = keys_by_block(&bytes).into_iter().flatten().collect();
    assert_eq!(written, BTreeSet::from([acct(1), acct(2)]));
}

/// **A full disk ends a save, which still says what it left out**: the
/// block it was writing is cut away, and the footer written after the
/// last whole one, or, with no room for it there, after the one before;
/// the file loads whole, the left out counted. Red: the bytes the disk
/// took of the block left in the file (the footer then finds no room,
/// and takes the place of the last whole block).
#[test]
fn a_full_disk_ends_a_save_that_says_what_it_left_out() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    for n in 0..200u32 {
        w.put(
            account(acct(n), 1_000 + u64::from(n), &[2; 300]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let (whole, all) = saved(&a, &[], None, 4_096);
    let (list, _) = blocks(&all);
    // Full inside a block's bytes; and 40 bytes into one, too few for the
    // footer, which then takes the place of the block before.
    for (room, blocks) in [(list[5].0 + 2_000, 5), (list[5].0 + 40, 4)] {
        let mut out = Mem {
            bytes: Vec::new(),
            room,
        };
        let s = write(&a, &mut std::iter::empty(), &asked(None), 4_096, &mut out).unwrap();
        assert_eq!((s.ended, s.blocks), (Some(Ended::FullDisk), blocks));
        assert_eq!(s.accounts + s.left_out.records, whole.accounts);
        assert_eq!(s.bytes, out.bytes.len() as u64);
        let (b, _) = store();
        let mut v = b.writer().unwrap();
        let (l, _) = loaded(&mut v, &out.bytes);
        assert_eq!(
            (l.outcome, l.accounts, l.left_out),
            (Outcome::Whole, s.accounts, Some(s.left_out))
        );
    }
}

/// **A cut file loads its whole blocks; a bad block ends the load
/// there.** The footer's digest names the file: the SHA-256 of the
/// header, the blocks' headers and the footer's fields. A file cut inside
/// a block's bytes, inside its header, at the end of a block and inside
/// the footer loads every block before the cut and nothing of the one it
/// is in; one byte changed in a block loads the blocks before it. Neither
/// is an error: each says how it ended. Red: a file believed only with
/// its footer (a cut one loads nothing); the CRC not read (the changed
/// block loads); the footer's fields left out of the digest.
#[test]
fn a_cut_file_loads_its_whole_blocks() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    for n in 0..120u32 {
        w.put(
            account(acct(n), 500 + u64::from(n), &[4; 200]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let (_, bytes) = saved(&a, &[], None, 3_000);
    let (list, end) = blocks(&bytes);
    let by_block = keys_by_block(&bytes);
    assert!(list.len() >= 5, "{}", list.len());
    // The file's name: the header, every block's header, the footer's
    // fields.
    let mut named: Vec<&[u8]> = vec![&bytes[..HEADER]];
    named.extend(
        list.iter()
            .map(|(at, _, _)| &bytes[*at..*at + BLOCK_HEADER]),
    );
    named.push(&bytes[end..end + 48]);
    assert_eq!(dad_wire::pda::sha256v(&named), footer_of(&bytes).sha256);
    let whole_before = |k: usize| by_block[..k].iter().map(Vec::len).sum::<usize>() as u64;
    let (at, len, _) = list[3];
    let cuts = [
        (at + BLOCK_HEADER + len / 2, 3),
        (at + 10, 3),
        (at, 3),
        (at + len, 4),
        (end + FOOTER / 2, list.len()),
        (end, list.len()),
    ];
    for (cut, whole) in cuts {
        let (b, _) = store();
        let mut v = b.writer().unwrap();
        let (l, _) = loaded(&mut v, &bytes[..cut]);
        assert_eq!(
            (l.outcome, l.blocks as usize, l.accounts),
            (Outcome::Cut, whole, whole_before(whole)),
            "cut at {cut}"
        );
        for k in by_block[whole..].iter().flatten() {
            assert_eq!(b.get(k), Got::NotHeld);
        }
    }
    let mut bad = bytes.clone();
    bad[at + BLOCK_HEADER + 7] ^= 1;
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let (l, _) = loaded(&mut v, &bad);
    assert_eq!((l.outcome, l.accounts), (Outcome::Bad, whole_before(3)));
}

/// **A collapsed store writes `.suspect` and replaces nothing**: after a
/// snapshot of 1,000 accounts, a store of 50 writes `.suspect`, the
/// snapshot and its `.prev` as they were; one of 200 replaces it, which
/// becomes `.prev`. A store at a bound lowered since (50 accounts, more
/// than a tenth of its bound) is not a collapse: it replaces. Red: the
/// tenth not read.
#[test]
fn a_collapsed_store_writes_suspect() {
    let dir = folder("suspect");
    let path = dir.join("snapshot");
    let s = Save {
        path: &path,
        max_bytes: None,
        registry: REGISTRY,
        chain: CHAIN,
        unix_s: 1,
    };
    let of = |n: u32, store: &Store| {
        let mut w = store.writer().unwrap();
        for k in 0..n {
            w.put(
                account(acct(k), 100, &[1; 1_000]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
        save(store, &mut std::iter::empty(), &s).unwrap()
    };
    let held = |p: &Path| {
        let (b, _) = store();
        let mut v = b.writer().unwrap();
        load(
            &mut v,
            &Load {
                path: p,
                registry: REGISTRY,
                chain: CHAIN,
            },
            &mut |_| {},
        )
        .accounts
    };
    assert_eq!(of(1_000, &store().0).kept, Kept::Current);
    assert_eq!(of(50, &store().0).kept, Kept::Suspect { last: 1_000 });
    assert_eq!(held(&path), 1_000);
    assert_eq!(held(&sibling(&path, ".suspect")), 50);
    assert!(!sibling(&path, ".prev").exists());
    assert_eq!(of(200, &store().0).kept, Kept::Current);
    assert_eq!((held(&path), held(&sibling(&path, ".prev"))), (200, 1_000));
    assert_eq!(of(1_000, &store().0).kept, Kept::Current);
    let (small, _) = bounded(400_000);
    assert_eq!(of(50, &small).kept, Kept::Current, "a lowered bound");
    assert_eq!(held(&path), 50);
}

/// Bytes as a disk takes them, written by a thread that takes a lock of
/// the store at each write: a debug build refuses a lock to a thread that
/// holds one (it panics), so a save that writes while it holds a lock
/// fails.
struct Probe<'s> {
    store: &'s Store,
    bytes: Vec<u8>,
}

impl Out for Probe<'_> {
    fn put(&mut self, b: &[u8]) -> io::Result<()> {
        drop(self.store.shards[0].read());
        self.bytes.extend_from_slice(b);
        Ok(())
    }

    fn cut(&mut self, len: u64) -> io::Result<()> {
        drop(self.store.shards[0].read());
        self.bytes.truncate(len as usize);
        Ok(())
    }
}

/// **During a save the writer waits for no more than a clone of a few
/// hundred rows**, never for a write: what it can wait for is a save's
/// hold of a shard's lock. While five saves of 4,000 accounts run, the
/// writer puts one every 50 µs, as a feed does; each save writes no byte
/// while it holds a lock (its writes are made by a thread that takes a
/// lock at each, which a debug build refuses to a thread holding one),
/// and looks at no more than [`HOLD`] places under one. What such a hold
/// lasts is measured, not held here: 0.24 to 0.5 ms at the longest of a
/// save in a debug build, and 4 ms or more where the saving thread was put
/// off its core while it held the lock (a machine at a load of 22 to 25
/// on 16 cores, in most saves); the page gives the figures of an
/// optimized build. Red: the records written while the lock is held (the
/// save's write refused its lock).
#[test]
fn during_a_save_the_writer_waits_for_no_more_than_a_clone_of_a_few_hundred_rows() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    for n in 0..4_000u32 {
        w.put(
            account(acct(n), 1_000, &[6; 512]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let mut n = 0u64;
    for _ in 0..5 {
        let done = AtomicBool::new(false);
        let (s, puts) = std::thread::scope(|scope| {
            let saver = scope.spawn(|| {
                let mut out = Probe {
                    store: &a,
                    bytes: Vec::new(),
                };
                let s = write(
                    &a,
                    &mut std::iter::empty(),
                    &asked(None),
                    16 << 10,
                    &mut out,
                );
                done.store(true, Ordering::Release);
                s.unwrap()
            });
            let (mut puts, mut next) = (0u32, Instant::now());
            // A save that panics ends the writer's turn too.
            while !done.load(Ordering::Acquire) && !saver.is_finished() {
                while Instant::now() < next {
                    std::hint::spin_loop();
                }
                next += Duration::from_micros(50);
                let k = acct((n * 7_919 % 4_000) as u32);
                w.put(
                    account(k, 2_000 + n, &[8; 512]),
                    Some(Role::Pool),
                    Origin::Feed,
                );
                n += 1;
                puts += 1;
            }
            (saver.join().unwrap(), puts)
        });
        assert!(s.most_places_a_hold <= HOLD);
        assert!(puts > 100, "{puts}");
    }
}

/// **An account written during a save is in it, once**: while a save of
/// 2,000 accounts older than a day runs, the writer writes each again, at
/// the head: when the last pass reaches it, an account the first pass
/// went by is of the freshest band. Every account is in the file, none
/// twice. Red: a pass taking its own band alone (what a write moved into
/// a band already passed is in none).
#[test]
fn an_account_written_during_a_save_is_in_it_once() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    let head = 1_000_000u64;
    w.slot(&slot(head));
    for n in 0..2_000u32 {
        w.put(
            account(acct(n), head - 300_000, &[6; 1_000]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let done = AtomicBool::new(false);
    let bytes = std::thread::scope(|scope| {
        let saver = scope.spawn(|| {
            let mut out = Mem::new();
            let s = write(
                &a,
                &mut std::iter::empty(),
                &asked(None),
                16 << 10,
                &mut out,
            );
            done.store(true, Ordering::Release);
            s.unwrap();
            out.bytes
        });
        let mut n = 0u32;
        while !done.load(Ordering::Acquire) {
            w.put(
                account(acct(n % 2_000), head, &[7; 1_000]),
                Some(Role::Pool),
                Origin::Feed,
            );
            n += 1;
        }
        saver.join().unwrap()
    });
    let keys: Vec<Address> = keys_by_block(&bytes).into_iter().flatten().collect();
    let once: BTreeSet<Address> = keys.iter().copied().collect();
    assert_eq!((keys.len(), once.len()), (2_000, 2_000));
}

/// **An account forgotten and admitted again while a save runs loads
/// once, at its freshest copy.** At the bound, while the save runs, the
/// oldest account (of shard 0) is forgotten for fresher ones and written
/// again: into a place a pass had taken for another key, it is taken
/// there, once; into a place no pass took, after the first pass took it
/// where it was, the file holds it twice, the later copy fresher, and the
/// load keeps that one. Red: a place taken whatever key it holds now (the
/// first case in the file no time, and not loaded); the later copy not
/// replacing the earlier (the second loaded at its older slot).
#[test]
fn an_account_forgotten_and_admitted_again_during_a_save_loads_at_its_freshest() {
    for (accounts, new_place, copies) in [(150u32, false, 1usize), (120, true, 2)] {
        let (a, _) = bounded(1 << 20);
        let mut w = a.writer().unwrap();
        let (base, mut gone) = (1_000_000u64, Vec::new());
        let k = (0..).map(acct).find(|k| a.locate(k).0 == 0).unwrap();
        w.slot(&slot(base));
        feed(&mut w, k, base, 4_000, &mut gone);
        let mut at = base;
        for m in 100..100 + accounts {
            at += 64;
            w.slot(&slot(at));
            feed(&mut w, acct(m), at, 4_000, &mut gone);
        }
        assert!(matches!(a.get(&k), Got::Present(..)));
        let head = at;
        let last = std::cell::Cell::new(0);
        let bytes = saved_while(&a, &mut w, &mut |w| {
            let (mut t, mut m, mut gone) = (head, 10_000u32, Vec::new());
            while w.store().get(&k) != Got::NotHeld {
                t += 1;
                w.slot(&slot(t));
                feed(w, acct(m), t, 4_000, &mut gone);
                m += 1;
            }
            // Another key of the shard takes the place let go; or every
            // place let go is given first.
            loop {
                let other = acct(m);
                m += 1;
                if w.store().locate(&other).0 == 0 {
                    feed(w, other, t, 4_000, &mut gone);
                    if !new_place || !w.store().shards[0].read().has_free() {
                        break;
                    }
                }
            }
            feed(w, k, t + 1, 4_000, &mut gone);
            last.set(t + 1);
        });
        let records = keys_by_block(&bytes)
            .into_iter()
            .flatten()
            .filter(|key| *key == k)
            .count();
        assert_eq!(records, copies, "new place: {new_place}");
        let (b, _) = bounded(1 << 22);
        let mut v = b.writer().unwrap();
        let (l, _) = loaded(&mut v, &bytes);
        assert!(
            matches!(b.get(&k), Got::Present(_, s, _) if s == last.get()),
            "new place {new_place}: {:?}, freshest {}",
            seen(b.get(&k)).1,
            last.get()
        );
        assert_eq!(l.fresher as usize, copies - 1);
    }
}

/// **A loaded row is not fresh, and what the limit forgot does not come
/// back**: a store that forgot the oldest of what it was fed is
/// saved and loaded: what it forgot is not held, what it held is at the
/// slot it was written at, unverified until a repair; when the feed
/// brings fresher accounts, every one the store forgets is a loaded one,
/// the oldest first, and every fresh one is held. Red: a record loaded at
/// the file's head.
#[test]
fn a_loaded_row_is_not_fresh_and_the_forgotten_do_not_come_back() {
    let (a, _) = bounded(1 << 20);
    let mut w = a.writer().unwrap();
    let (base, mut gone) = (1_000_000u64, Vec::new());
    for n in 0..1_000u32 {
        let at = base + 8 * u64::from(n);
        w.slot(&slot(at));
        feed(&mut w, acct(n), at, 4_000, &mut gone);
    }
    let forgotten: Vec<u32> = (0..1_000)
        .filter(|n| a.get(&acct(*n)) == Got::NotHeld)
        .collect();
    assert!(forgotten.len() > 600, "{}", forgotten.len());
    let (_, bytes) = saved(&a, &[], None, BLOCK);
    let (b, ledger) = bounded(1 << 20);
    let mut v = b.writer().unwrap();
    let (l, _) = loaded(&mut v, &bytes);
    assert!(l.accounts > 100, "{}", l.accounts);
    for n in &forgotten {
        assert_eq!(b.get(&acct(*n)), Got::NotHeld, "account {n} came back");
    }
    let mut loaded_keys = BTreeSet::new();
    for n in 0..1_000u32 {
        if let Got::Present(_, slot, _) = b.get(&acct(n)) {
            assert!(
                matches!(a.get(&acct(n)), Got::Present(_, s, _) if s == slot),
                "{n}"
            );
            assert!(b.unverified(slot));
            loaded_keys.insert(acct(n));
        }
    }
    // The hole ends past the freshest account the file holds.
    let freshest = (0..1_000u32)
        .filter_map(|n| match a.get(&acct(n)) {
            Got::Present(_, slot, _) => Some(slot),
            _ => None,
        })
        .max()
        .unwrap();
    assert_eq!(b.coverage().covered_since, freshest + 1);
    let head = a.head() + 20_000;
    let mut gone = Vec::new();
    for n in 0..150u32 {
        v.slot(&slot(head + u64::from(n)));
        feed(
            &mut v,
            acct(10_000 + n),
            head + u64::from(n),
            4_000,
            &mut gone,
        );
    }
    assert!(!gone.is_empty());
    assert!(b.held() <= bound(&ledger));
    for e in &gone {
        assert!(loaded_keys.contains(&e.key), "a fresh account went: {e:?}");
    }
    for n in 0..150u32 {
        assert_ne!(b.get(&acct(10_000 + n)), Got::NotHeld);
    }
    // Oldest first, by the buckets of 64 slots forgetting reads.
    let bucket = |k: &Address| match a.get(k) {
        Got::Present(_, slot, _) => bucket_of(slot),
        _ => u64::MAX,
    };
    let freshest_gone = gone.iter().map(|e| bucket(&e.key)).max();
    let oldest_kept = loaded_keys
        .iter()
        .filter(|k| b.get(k) != Got::NotHeld)
        .map(bucket)
        .min();
    assert!(
        oldest_kept.is_none() || freshest_gone <= oldest_kept,
        "{freshest_gone:?} {oldest_kept:?}"
    );
}

/// **Stopped pools reload, into a table of its own bound**: a file of 40
/// stopped pools and 40 open ones hands each back, in order, one at a
/// time; a table that holds 16 and forgets the least fresh is left at 16,
/// the freshest, and takes the next. A block of pools that says it holds
/// more than it does is not believed. Red: the table reserved from the
/// header (made to the size the file says, refusing past it, as a table
/// sized from a file did): full after the load, it refuses the next pool.
#[test]
fn stopped_pools_reload_into_a_table_of_its_own_bound() {
    let (a, _) = store();
    let pools: Vec<Pool> = (0..40u32)
        .map(|n| Pool::Stopped {
            address: acct(n),
            slot: 5_000 + u64::from(n),
            bytes: vec![n as u8; 100 + n as usize].into(),
        })
        .chain((40..80u32).map(|n| Pool::Open {
            address: acct(n),
            venue: 13 + (n % 3) as u16,
            mint: acct(1_000 + n),
            freshness: 4_000 + u64::from(n),
        }))
        .collect();
    let (s, bytes) = saved(&a, &pools, None, 1_500);
    assert_eq!(s.pools, 80);

    /// The stopped pools' table as the index keeps one: a bound, and the
    /// least fresh forgotten to admit.
    struct Table {
        bound: usize,
        rows: Vec<(u64, Address)>,
    }
    impl Table {
        fn admit(&mut self, slot: u64, address: Address) -> bool {
            if self.rows.len() >= self.bound {
                let (at, _) = self
                    .rows
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, r)| r.0)
                    .unwrap();
                if self.rows[at].0 > slot {
                    return true;
                }
                self.rows.swap_remove(at);
            }
            self.rows.push((slot, address));
            true
        }
    }
    let mut table = Table {
        bound: 16,
        rows: Vec::new(),
    };
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let mut back = Vec::new();
    let l = read(&mut v, Cursor::new(&bytes[..]), &fp(), &mut |p| {
        if let Pool::Stopped { address, slot, .. } = &p {
            assert!(table.admit(*slot, *address));
        }
        back.push(p);
    });
    assert_eq!((l.outcome, l.pools), (Outcome::Whole, 80));
    assert_eq!(back, pools);
    assert_eq!(table.rows.len(), 16);
    let least = table.rows.iter().map(|r| r.0).min().unwrap();
    assert_eq!(least, 5_000 + 40 - 16);
    assert!(table.admit(9_000, acct(9_000)));
    assert!(table.rows.iter().any(|r| r.1 == acct(9_000)));
    assert_eq!(table.rows.len(), 16);

    let (list, _) = blocks(&bytes);
    let (at, len, mut h) = list[0];
    h.records += 1;
    h.crc32c = h.crc_of(&bytes[at + BLOCK_HEADER..at + len]);
    let mut lying = bytes.clone();
    lying[at..at + BLOCK_HEADER].copy_from_slice(&h.bytes());
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let (l, back) = loaded(&mut v, &lying);
    assert_eq!((l.outcome, l.pools, back.len()), (Outcome::Bad, 0, 0));
}

/// **A file of another version, of another registry, not a snapshot or
/// missing starts cold, saying why**, and takes nothing; a snapshot
/// missing, or one that does not load, beside the one it replaced loads
/// that one. Red: `.prev` read only where the snapshot is missing.
#[test]
fn another_version_or_registry_starts_cold_saying_why() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    w.put(
        account(acct(1), 10, &[1; 10]),
        Some(Role::Pool),
        Origin::Feed,
    );
    let (_, bytes) = saved(&a, &[], None, BLOCK);
    let cold = |bytes: &[u8], registry: [u8; 32]| {
        let (b, _) = store();
        let mut v = b.writer().unwrap();
        let l = read(
            &mut v,
            Cursor::new(bytes),
            &fingerprint(&registry, &CHAIN),
            &mut |_| {},
        );
        assert_eq!((l.accounts, b.get(&acct(1))), (0, Got::NotHeld));
        l.outcome
    };
    let mut other = bytes.clone();
    other[8] = 2;
    assert_eq!(
        cold(&other, REGISTRY),
        Outcome::Cold(Cold::Version {
            version: 2,
            flags: 0
        })
    );
    assert_eq!(cold(&bytes, [0x43; 32]), Outcome::Cold(Cold::Foreign));
    assert_eq!(
        cold(&bytes[1..], REGISTRY),
        Outcome::Cold(Cold::NotASnapshot)
    );
    assert_eq!(
        cold(&bytes[..20], REGISTRY),
        Outcome::Cold(Cold::NotASnapshot)
    );
    let dir = folder("cold");
    let path = dir.join("snapshot");
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let asked = Load {
        path: &path,
        registry: REGISTRY,
        chain: CHAIN,
    };
    assert_eq!(
        load(&mut v, &asked, &mut |_| {}).outcome,
        Outcome::Cold(Cold::Missing)
    );
    std::fs::write(sibling(&path, ".prev"), &bytes).unwrap();
    let l = load(&mut v, &asked, &mut |_| {});
    assert_eq!(
        (l.outcome, l.source, l.accounts),
        (Outcome::Whole, Some(Source::Prev), 1)
    );
    // A snapshot whose header does not read: the one it replaced loads.
    std::fs::write(&path, b"not a snapshot").unwrap();
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let l = load(&mut v, &asked, &mut |_| {});
    assert_eq!(
        (l.outcome, l.source, l.accounts),
        (Outcome::Whole, Some(Source::Prev), 1)
    );
}

/// An `Out` that runs `act` on the writer once, after the first block was
/// put: the writer writing while a save runs, at a point the test chooses.
struct Hook<'a, 'b> {
    bytes: Vec<u8>,
    w: &'a mut Writer<'b>,
    fired: bool,
    act: &'a mut dyn FnMut(&mut Writer<'b>),
}

impl Out for Hook<'_, '_> {
    fn put(&mut self, b: &[u8]) -> io::Result<()> {
        self.bytes.extend_from_slice(b);
        if !self.fired && self.bytes.len() > HEADER {
            self.fired = true;
            (self.act)(self.w);
        }
        Ok(())
    }

    fn cut(&mut self, len: u64) -> io::Result<()> {
        self.bytes.truncate(len as usize);
        Ok(())
    }
}

/// The snapshot of the store `w` writes, `act` run on the writer after the
/// save's first block.
fn saved_while(store: &Store, w: &mut Writer<'_>, act: &mut dyn FnMut(&mut Writer<'_>)) -> Vec<u8> {
    let mut hook = Hook {
        bytes: Vec::new(),
        w,
        fired: false,
        act,
    };
    write(
        store,
        &mut std::iter::empty(),
        &asked(None),
        8_192,
        &mut hook,
    )
    .unwrap();
    hook.bytes
}

/// What a router does when its loop starts after a load: the feed's first
/// slot, the hole of its first session, the repair of it done; then
/// whether a write of the feed after it is verified.
fn started(w: &mut Writer<'_>, first: u64) -> bool {
    w.slot(&slot(first));
    w.gap(&Gap {
        last: 0,
        resume: first,
        cause: GapCause::Started,
    });
    w.repaired(first);
    w.put(
        account(acct(90_000), first + 1, &[1; 10]),
        Some(Role::Pool),
        Origin::Feed,
    );
    !w.store().unverified(first + 1)
}

/// **Nothing a load uses is unchecked: the hole a load leaves ends past
/// the accounts the checked blocks hold, never at the header's slot.** A
/// file whose header's slot has one bit changed (bit 40) loads its blocks
/// and is `Bad` at its footer, whose digest names the header as written;
/// its slot is not told; and once the loop's first session's hole is
/// repaired, a write of the feed is verified, as after the good file. An
/// account the writer wrote while the save ran, past the slot the header
/// holds, loads unverified with the others. Red: the hole taken from the
/// header's slot (the feed's writes unverified for ever after the
/// damaged file; the account written during the save loaded verified).
#[test]
fn the_hole_a_load_leaves_ends_past_what_its_checked_blocks_hold() {
    // The keys' hash is keyed the same at every run: under a random one, all
    // 100 accounts miss the last shard once in some 600 runs.
    let ledger = store().1;
    let a = Store::with_secret(ledger, &[OWNER], 16, [1, 2, 3, 4, 5]);
    let mut w = a.writer().unwrap();
    let head = 1_000_000u64;
    w.slot(&slot(head));
    w.settled(head);
    for n in 0..100u32 {
        w.put(
            account(acct(n), head - 1_000 + u64::from(n), &[3; 100]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let (_, good) = saved(&a, &[], None, BLOCK);
    let mut damaged = good.clone();
    damaged[12 + 5] ^= 0x01;
    for (bytes, outcome) in [(&good, Outcome::Whole), (&damaged, Outcome::Bad)] {
        let (b, _) = store();
        let mut v = b.writer().unwrap();
        let (l, _) = loaded(&mut v, bytes);
        assert_eq!((l.outcome, l.accounts), (outcome, 100));
        assert_eq!(l.settled, (outcome == Outcome::Whole).then_some(head));
        assert!(b.unverified(head - 901), "loaded, not repaired yet");
        assert!(
            started(&mut v, head + 100),
            "{outcome:?}: {:?}",
            b.coverage()
        );
    }
    // An account of the last shard, written again once the save has
    // begun, at the head + 5.
    let late = (0..100u32).map(acct).find(|k| a.locate(k).0 == 15).unwrap();
    let bytes = saved_while(&a, &mut w, &mut |w| {
        w.slot(&slot(head + 5));
        w.put(
            account(late, head + 5, &[2; 100]),
            Some(Role::Pool),
            Origin::Feed,
        );
    });
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let (l, _) = loaded(&mut v, &bytes);
    assert_eq!(l.settled, Some(head));
    assert!(matches!(b.get(&late), Got::Present(_, s, _) if s == head + 5));
    assert!(b.unverified(head + 5) && b.unverified(head - 1_000));
}

/// **What only a footer says is believed only when the file's digest
/// checks**: one bit of the footer's count of records left out changed,
/// the file loads its blocks, is `Bad`, and tells no count left out, no
/// slot and no time. Red: the digest not checked (the load `Whole`,
/// 268,435,456 records said left out).
#[test]
fn what_a_footer_says_is_believed_only_when_the_digest_checks() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    for n in 0..50u32 {
        w.put(
            account(acct(n), 10, &[1; 200]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let (_, mut bytes) = saved(&a, &[], None, BLOCK);
    let end = bytes.len() - FOOTER;
    bytes[end + 24 + 3] ^= 0x10;
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let (l, _) = loaded(&mut v, &bytes);
    assert_eq!(
        (l.outcome, l.accounts, l.left_out, l.settled, l.unix_s),
        (Outcome::Bad, 50, None, None, None)
    );
}

/// **A file of another chain starts cold**, though of the same registry:
/// the fingerprint a file is loaded by names the chain. A file of a chain
/// whose slots run higher, loaded, would hold its accounts over every
/// write of this chain's feed and reads. Red: a fingerprint of the
/// registry alone (the file loaded whole, the feed's write `Older`).
#[test]
fn a_file_of_another_chain_starts_cold() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    w.slot(&slot(2_000_000));
    w.put(
        account(acct(1), 1_999_000, &[9; 100]),
        Some(Role::Pool),
        Origin::Feed,
    );
    let mut out = Mem::new();
    let other = Save {
        chain: [0x22; 32],
        ..asked(None)
    };
    write(&a, &mut std::iter::empty(), &other, BLOCK, &mut out).unwrap();
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let (l, _) = loaded(&mut v, &out.bytes);
    assert_eq!((l.outcome, l.accounts), (Outcome::Cold(Cold::Foreign), 0));
    let put = v.put(
        account(acct(1), 1_000_101, &[1; 100]),
        Some(Role::Pool),
        Origin::Feed,
    );
    assert!(matches!(put, Put::New(_)), "{put:?}");
}

/// **A save weighs itself only against a snapshot this router would
/// load**: after a snapshot of 1,000 accounts of another registry, which
/// this router does not load, its saves of 30, 60 and 90 accounts each
/// replace the snapshot; after one of its own whose footer has one bit
/// changed (bit 48 of its count of records), a save of 1,000 replaces it.
/// A save under a tenth of a snapshot of its own still is `.suspect`.
/// Red: the last snapshot's footer believed unchecked (each of those
/// saves `.suspect`, the last against 281,474,976,711,656 records).
#[test]
fn a_save_weighs_itself_only_against_a_snapshot_it_would_load() {
    let dir = folder("weighs");
    let path = dir.join("snapshot");
    let save_of = |n: u32, registry: [u8; 32]| {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        for k in 0..n {
            w.put(
                account(acct(k), 100, &[1; 200]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
        let asked = Save {
            path: &path,
            registry,
            ..asked(None)
        };
        save(&store, &mut std::iter::empty(), &asked).unwrap().kept
    };
    assert_eq!(save_of(1_000, [0x43; 32]), Kept::Current);
    for n in [30, 60, 90] {
        assert_eq!(save_of(n, REGISTRY), Kept::Current, "{n} accounts");
    }
    assert_eq!(save_of(1_000, REGISTRY), Kept::Current);
    let mut bytes = std::fs::read(&path).unwrap();
    let end = bytes.len() - FOOTER;
    bytes[end + 8 + 6] ^= 0x01;
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(save_of(1_000, REGISTRY), Kept::Current);
    assert_eq!(save_of(50, REGISTRY), Kept::Suspect { last: 1_000 });
}

/// A file of one block of `records`, of accounts, as a save writes one:
/// what a save never writes made into a file a load takes whole.
fn crafted(records: &[format::Record<'_>]) -> Vec<u8> {
    let header = format::Header {
        version: VERSION,
        flags: 0,
        settled: 0,
        unix_s: 1,
        fingerprint: fp(),
    }
    .bytes();
    let mut stored = Vec::new();
    for r in records {
        r.write(&mut stored);
    }
    let fresh = records.iter().map(format::Record::fresh);
    let mut block = Block {
        kind: format::ACCOUNTS,
        codec: format::RAW,
        reserved: 0,
        records: records.len() as u32,
        raw: stored.len() as u32,
        stored: stored.len() as u32,
        crc32c: 0,
        freshest: fresh.clone().max().unwrap_or(0),
        least: fresh.min().unwrap_or(0),
    };
    block.crc32c = block.crc_of(&stored);
    let mut names = format::Names::new(header);
    names.push(block.bytes());
    let mut footer = Footer {
        blocks: 1,
        records: records.len() as u64,
        bytes: (BLOCK_HEADER + stored.len()) as u64,
        left_records: 0,
        left_bytes: 0,
        least_kept: block.least,
        sha256: [0; 32],
    };
    footer.sha256 = names.digest(&footer.fields()).unwrap();
    [&header[..], &block.bytes(), &stored, &footer.bytes()].concat()
}

/// The `Clock` sysvar's bytes at `slot`.
fn clock_at(slot: u64) -> Vec<u8> {
    let mut clock = vec![0u8; 40];
    clock[..8].copy_from_slice(&slot.to_le_bytes());
    clock
}

/// **A record replaces nothing the chain wrote, and fills no watched
/// input**: a file holding, at slot 200, an account the feed wrote at 100
/// and one a read took at 300, and a `Clock` fresher than the store's,
/// loads only the account the store did not hold; the others keep what
/// the chain wrote, the clock its own. A save never writes such a file:
/// it is made. Red: the records put as reads (the feed's account and the
/// clock replaced).
#[test]
fn a_record_replaces_nothing_the_chain_wrote_and_fills_no_watched_input() {
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    v.slot(&slot(1_000));
    let (fed, read, new) = (acct(1), acct(2), acct(3));
    v.put(account(fed, 100, &[1; 50]), Some(Role::Pool), Origin::Feed);
    v.put(account(read, 300, &[2; 50]), Some(Role::Pool), Origin::Read);
    v.put(
        account(CLOCK_SYSVAR, 950, &clock_at(950)),
        None,
        Origin::Feed,
    );
    let clock = b.clock();
    assert!(clock.is_some());
    let later = clock_at(990);
    let record = |key: Address, slot: u64, data: &'static [u8]| format::Record::Account {
        key,
        owner: OWNER,
        lamports: 9,
        slot,
        flags: 0,
        data,
    };
    let mut records = vec![
        record(fed, 200, &[7; 50]),
        record(read, 200, &[7; 50]),
        record(new, 200, &[7; 50]),
    ];
    records.push(format::Record::Account {
        key: CLOCK_SYSVAR,
        owner: OWNER,
        lamports: 9,
        slot: 990,
        flags: 0,
        data: &later,
    });
    let (l, _) = loaded(&mut v, &crafted(&records));
    assert_eq!((l.outcome, l.accounts, l.older), (Outcome::Whole, 1, 3));
    assert!(matches!(b.get(&fed), Got::Present(a, 100, _) if a.data[0] == 1));
    assert!(matches!(b.get(&read), Got::Present(a, 300, _) if a.data[0] == 2));
    assert!(matches!(b.get(&new), Got::Present(_, 200, _)));
    assert_eq!(b.clock(), clock);
}

/// **An account whose owner is past the owners' table is saved with its
/// owner**: 65,534 owners numbered by the writes the store dropped fill
/// the table, the next is kept beside its row, and its account is written
/// and loads with it, nothing left out. Red: that owner read as none (the
/// account left out, counted, and not loaded).
#[test]
fn an_owner_past_the_owners_table_is_saved_with_its_account() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    for n in 0..65_534u32 {
        w.put(
            AccountWrite {
                owner: acct(1_000_000 + n),
                ..account(acct(2_000_000 + n), 10, &[])
            },
            None,
            Origin::Feed,
        );
    }
    let past = Address::new_from_array([0x99; 32]);
    let k = acct(1);
    w.put(
        AccountWrite {
            owner: past,
            ..account(k, 10, &[5; 20])
        },
        Some(Role::Pool),
        Origin::Feed,
    );
    {
        let (s, tag) = a.locate(&k);
        let shard = a.shards[s as usize].read();
        let row = shard.find(tag, &k).and_then(|f| shard.row(f.place));
        assert_eq!(row.map(|r| r.owner), Some(crate::owners::OVERFLOW));
    }
    let (s, bytes) = saved(&a, &[], None, BLOCK);
    assert_eq!((s.accounts, s.left_out), (1, Left::default()));
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let (l, _) = loaded(&mut v, &bytes);
    assert_eq!(l.accounts, 1);
    assert!(matches!(b.get(&k), Got::Present(a, 10, _) if a.owner == past));
}

/// **The headers a digest is checked with are kept up to a bound, never
/// as many as a file has**: a file of 65,537 blocks of one account each,
/// one past [`format::MAX_BLOCKS`], its digest true, loads its blocks and
/// is not believed `Whole`, and a save does not weigh itself against it.
/// Red: every block's header kept (the file `Whole`, and a save of 50
/// accounts `.suspect` against it).
#[test]
fn the_headers_a_digest_is_checked_with_are_kept_up_to_a_bound() {
    let blocks = format::MAX_BLOCKS as u32 + 1;
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    for n in 0..blocks {
        w.put(account(acct(n), 10, &[]), Some(Role::Pool), Origin::Feed);
    }
    let mut out = Mem::new();
    let s = write(&a, &mut std::iter::empty(), &asked(None), 1, &mut out).unwrap();
    assert_eq!((s.blocks, s.accounts), (blocks, u64::from(blocks)));
    let (b, _) = store();
    let mut v = b.writer().unwrap();
    let (l, _) = loaded(&mut v, &out.bytes);
    assert_eq!(
        (l.outcome, l.blocks, l.accounts, l.left_out),
        (Outcome::Bad, blocks, u64::from(blocks), None)
    );
    let dir = folder("headers");
    let path = dir.join("snapshot");
    std::fs::write(&path, &out.bytes).unwrap();
    let (small, _) = store();
    let mut w = small.writer().unwrap();
    for n in 0..50u32 {
        w.put(
            account(acct(n), 10, &[1; 10]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let asked = Save {
        path: &path,
        ..asked(None)
    };
    let kept = save(&small, &mut std::iter::empty(), &asked).unwrap().kept;
    assert_eq!(kept, Kept::Current);
}

/// **`snapshot-io` and `save-under-load`, on made-up accounts**: what a
/// save and a load of a store of a made-up mix cost, in time and bytes,
/// and how long the writer waits while a save runs. A measurement, not a
/// proof: run alone, optimized, with
/// `cargo test --release -p dad-store snapshot::tests::measure -- --ignored --nocapture`.
#[test]
#[ignore]
fn measure() {
    let accounts: u32 = std::env::var("DAD_SNAPSHOT_MEASURE_ACCOUNTS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(300_000);
    // Lengths in the proportions of a made-up mix: vaults and mints,
    // pools, configs, arrays.
    let len = |n: u32| match n % 20 {
        0..=11 => 165,
        12..=16 => 300 + (n % 7) as usize * 100,
        17..=18 => 1_544,
        _ => 10_240,
    };
    let unbounded = || {
        let ledger = Ledger::new(None, &[ROWS, DATA, BALANCES]).unwrap().0;
        Store::new(Arc::new(ledger), &[OWNER], 1_024)
    };
    let a = unbounded();
    let mut w = a.writer().unwrap();
    let head = 300_000_000u64;
    w.slot(&slot(head));
    for n in 0..accounts {
        let at = head - u64::from(n) % 250_000;
        w.put(
            account(acct(n), at, &vec![n as u8; len(n)]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    // What a block's CRC and digest cost alone, on a block of 4 MiB.
    let block = vec![0x5au8; BLOCK];
    let (started, mut sink) = (Instant::now(), 0u32);
    for _ in 0..64 {
        sink ^= format::crc32c(0, &block);
    }
    let crc = 256.0 * 1.048_576 / started.elapsed().as_secs_f64();
    let started = Instant::now();
    for _ in 0..16 {
        sink ^= u32::from(dad_wire::pda::sha256v(&[&block])[0]);
    }
    let sha = 64.0 * 1.048_576 / started.elapsed().as_secs_f64();
    println!("snapshot-io: CRC-32C {crc:.0} MB/s, SHA-256 {sha:.0} MB/s ({sink})");
    let started = Instant::now();
    let mut out = Mem::new();
    let in_memory = write(&a, &mut std::iter::empty(), &asked(None), BLOCK, &mut out).unwrap();
    println!(
        "snapshot-io: written to memory, no disk: {:.2} s for {:.1} MB",
        started.elapsed().as_secs_f64(),
        in_memory.bytes as f64 / 1e6
    );
    drop(out);
    let dir = folder("measure");
    let path = dir.join("snapshot");
    let s = Save {
        path: &path,
        max_bytes: None,
        registry: REGISTRY,
        chain: CHAIN,
        unix_s: 1,
    };
    let started = Instant::now();
    let saved = save(&a, &mut std::iter::empty(), &s).unwrap();
    let quiet = started.elapsed();
    let mb = saved.bytes as f64 / 1e6;
    println!(
        "snapshot-io: {accounts} accounts, {mb:.1} MB, {} blocks: save {:.2} s ({:.0} MB/s), longest hold {:?}",
        saved.blocks,
        quiet.as_secs_f64(),
        mb / quiet.as_secs_f64(),
        saved.longest_hold
    );
    let b = unbounded();
    let mut v = b.writer().unwrap();
    let started = Instant::now();
    let l = load(
        &mut v,
        &Load {
            path: &path,
            registry: REGISTRY,
            chain: CHAIN,
        },
        &mut |_| {},
    );
    let took = started.elapsed();
    println!(
        "snapshot-io: load {:.2} s ({:.0} MB/s), {} accounts, {:?}",
        took.as_secs_f64(),
        mb / took.as_secs_f64(),
        l.accounts,
        l.outcome
    );
    let done = AtomicBool::new(false);
    let (busy, mut waits) = std::thread::scope(|scope| {
        let saver = scope.spawn(|| {
            let started = Instant::now();
            let saved = save(&a, &mut std::iter::empty(), &s).unwrap();
            done.store(true, Ordering::Release);
            (started.elapsed(), saved)
        });
        let mut waits = Vec::new();
        let mut n = 0u64;
        while !done.load(Ordering::Acquire) {
            let k = acct((n * 7_919 % u64::from(accounts)) as u32);
            let t = Instant::now();
            w.put(
                account(k, head + 1 + n / 1_000, &[8; 165]),
                Some(Role::Pool),
                Origin::Feed,
            );
            waits.push(t.elapsed());
            n += 1;
        }
        (saver.join().unwrap(), waits)
    });
    waits.sort();
    let at = |q: f64| waits[((waits.len() as f64 - 1.0) * q) as usize];
    println!(
        "save-under-load: save {:.2} s ({} bytes, {:?}) while the writer put {} accounts ({:.0} a second); its puts: median {:?}, 99 % {:?}, 99.9 % {:?}, longest {:?}; longest hold {:?}",
        busy.0.as_secs_f64(),
        busy.1.bytes,
        busy.1.kept,
        waits.len(),
        waits.len() as f64 / busy.0.as_secs_f64(),
        at(0.5),
        at(0.99),
        at(0.999),
        waits[waits.len() - 1],
        busy.1.longest_hold
    );
}

/// **A file read whole names the slot a restart resumes from**, 64 slots
/// below the slot the writer last said settled; a file whose header was
/// changed (its digest no longer checks) or cut short names none, nor does
/// a cold store: their start reads everything again. Saved while a slot
/// the chain left is not read again, it names one below that slot; saved
/// while a repair runs, none. Red: the header's slot believed from a file
/// not read whole, or a file saved mid-repair naming one.
#[test]
fn a_file_read_whole_names_the_slot_a_restart_resumes_from() {
    let (a, _) = store();
    let mut w = a.writer().unwrap();
    let head = 1_000_000u64;
    w.slot(&slot(head));
    w.settled(head - 2);
    for n in 0..100u32 {
        w.put(
            account(acct(n), head - 1_000 + u64::from(n), &[3; 100]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }
    let (_, good) = saved(&a, &[], None, BLOCK);
    let mut damaged = good.clone();
    damaged[12 + 5] ^= 0x01;
    let cut = &good[..good.len() - 10];
    let resume = head - 2 - RESUME_MARGIN;
    let resumes = |bytes: &[u8]| {
        let (b, _) = store();
        let mut v = b.writer().unwrap();
        let _ = loaded(&mut v, bytes);
        b.resume_from()
    };
    assert_eq!(resumes(&good), Some(resume));
    assert_eq!(resumes(&damaged), None);
    assert_eq!(resumes(cut), None);
    let (b, _) = store();
    assert_eq!(b.resume_from(), None);
    // A slot the chain left, not read again yet: below it.
    assert!(w.dead(head - 300));
    let (_, left) = saved(&a, &[], None, BLOCK);
    assert_eq!(resumes(&left), Some(head - 301 - RESUME_MARGIN));
    w.alive(head - 300);
    // A repair under way: none.
    w.gap(&Gap {
        last: head - 1,
        resume: head + 1,
        cause: GapCause::Detached,
    });
    let (_, repairing) = saved(&a, &[], None, BLOCK);
    assert_eq!(resumes(&repairing), None);
    w.repaired(head + 1);
    let (_, repaired) = saved(&a, &[], None, BLOCK);
    assert_eq!(resumes(&repaired), Some(resume));
}
