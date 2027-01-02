//! **The ranks of a pair of many pools**: kept by the ranker, read with
//! nothing priced, the best at every amount.

#![forbid(unsafe_code)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_budget::{Bound, Ledger, PartSpec, Tier};
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings, Ranker, RANKS, RANKS_BYTES, RANK_EVERY};
use dad_ingest::{
    AccountWrite, Follower, Gap, GapCause, SlotSeen, SlotStatus, Store, WriteOrder, Writer,
};
use dad_search::market::{
    Edges, Market, MintId, Pinned, PoolId, Status, RANKED, RANK_AMOUNTS, TOP,
};
use dad_store::Origin;
use dad_testkit::accounts::{account, address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::CLOCK_SYSVAR;
use dad_venue::{Account, Accounts, Address, Held, Mode, Query, Registry, Venue, Walk};

/// The sysvars' owner.
const SYSVARS: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");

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

/// A store and an index of no limit, the index's ranks bounded at
/// `ranks` bytes, and its ledger.
fn parts(ranks: u64) -> (Arc<Store>, Arc<Index>, Arc<Ledger>) {
    let mut specs = dad_store::PARTS.to_vec();
    specs.extend(dad_index::PARTS.iter().filter(|p| p.name != RANKS.name));
    specs.push(PartSpec {
        name: RANKS.name,
        tier: Tier::Fixed,
        bound: Bound::Bytes(ranks),
    });
    let ledger = Arc::new(Ledger::new(None, &specs).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 4));
    let index = Index::new(
        registry(),
        store.clone(),
        ledger.clone(),
        dir,
        &IndexSettings::default(),
    );
    (store, index, ledger)
}

/// The `Clock` sysvar at `slot`.
fn clock(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    account(SYSVARS, bytes, 1)
}

/// Writes `keys` of `chain` and the clock at `slot`, then a boundary.
fn feed(w: &mut Writer<'_>, f: &mut IndexFollower, chain: &Chain, keys: &[Address], slot: u64) {
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    let clock = clock(slot);
    // An account the chain has not: its absence, a write of no lamports.
    let gone = Account {
        data: Vec::new().into(),
        owner: Address::default(),
        lamports: 0,
    };
    let writes = keys
        .iter()
        .map(|k| match Accounts::get(chain, k) {
            Held::Present(a) => (*k, a),
            _ => (*k, gone.clone()),
        })
        .chain([(CLOCK_SYSVAR, clock)]);
    for (key, account) in writes {
        let write = AccountWrite {
            key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data.clone(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        let role = f.role(&write);
        let put = w.put(write.clone(), role, Origin::Feed);
        f.written(w, &put, &write);
    }
    f.boundary(w);
}

fn accounts(spec: &VaultsSpec) -> [Address; 5] {
    let s = spec.state;
    [spec.key, s.base, s.quote, s.base_vault, s.quote_vault]
}

/// The `n`th pool of the pair: deep or shallow, cheap or dear, so that
/// which pays most changes with the amount; its address made so that the
/// order the pools came in is not the order of their texts.
fn pool(n: u64, a: Address, b: Address) -> VaultsSpec {
    // The better its price, the shallower: from 10⁹ to 10¹⁵ of each.
    let scale = 10u64.pow(9 + (n % 7) as u32);
    let ratio = 100 + (n * 5) % 13 + 2 * (6 - n % 7);
    VaultsSpec::new(
        address(&format!("{:05} ranked", (n * 7_919) % 100_000)),
        a,
        b,
        [scale * 100, scale * ratio],
    )
    .fee((n % 11) as u16)
}

/// The number of the pool at `key`, among the pair's.
fn id_of(index: &Index, a: MintId, b: MintId, key: &Address) -> Option<PoolId> {
    let mut edges = Edges::new();
    index.pair(a, b, &mut edges);
    edges
        .iter()
        .map(|e| e.pool)
        .find(|p| index.pool(*p).is_some_and(|pin| pin.held().key == *key))
}

/// **The best of a pair, priced pool by pool**: every pool of the pair
/// that prices at `amount` of `input`, most first, ties in the pair's
/// order, the first [`TOP`].
fn best(index: &Index, a: MintId, b: MintId, input: MintId, amount: u64) -> Vec<PoolId> {
    let mut edges = Edges::new();
    index.pair(a, b, &mut edges);
    let clock = index.clock().unwrap();
    let input = index.mint_info(input).key;
    let mut paid: Vec<(u64, usize, PoolId)> = edges
        .iter()
        .enumerate()
        .filter_map(|(at, e)| {
            let pin = index.pool(e.pool)?;
            let held = pin.held();
            let q = held.pool.quote(&Query {
                accounts: held.accounts,
                clock: &clock,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            });
            Some((q.ok()?.amount, at, e.pool))
        })
        .collect();
    paid.sort_by(|x, y| y.0.cmp(&x.0).then(x.1.cmp(&y.1)));
    paid.into_iter().take(TOP).map(|p| p.2).collect()
}

/// What the index's ranks hold for `input` at `band`.
fn top(index: &Index, a: MintId, b: MintId, input: MintId, band: u8) -> Vec<PoolId> {
    let mut out = [PoolId::default(); TOP];
    let n = index.top(a, b, input, band, &mut out);
    out[..n].to_vec()
}

/// A pair of `n` pools on `chain`, fed at `slot`; their specs and the
/// pair's mints.
fn fill(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    index: &Index,
    chain: &mut Chain,
    n: u64,
    slot: u64,
) -> (Vec<VaultsSpec>, [MintId; 2]) {
    let (a, b) = (address("ranked mint a"), address("ranked mint b"));
    let specs: Vec<VaultsSpec> = (0..n).map(|i| pool(i, a, b)).collect();
    for spec in &specs {
        spec.put(chain);
    }
    let keys: Vec<Address> = specs.iter().flat_map(accounts).collect();
    feed(w, f, chain, &keys, slot);
    (specs, [index.mint(&a).unwrap(), index.mint(&b).unwrap()])
}

/// The index's ranker, the one it gives.
fn ranker(index: &Arc<Index>) -> Ranker {
    let ranker = index.ranker().unwrap();
    assert!(index.ranker().is_none(), "one ranker");
    ranker
}

/// **The ranks of a pair of two hundred pools hold the best at every
/// amount**, both ways: what the ranker made is, rung by rung, the eight
/// pools that pay most, priced pool by pool, most first, ties in the
/// pair's order; and reading them prices nothing (red: the pools ranked
/// in the order they came).
#[test]
fn the_ranks_of_a_pair_of_two_hundred_pools_hold_the_best_at_every_amount() {
    let (store, index, ledger) = parts(16 << 20);
    let (mut w, mut f) = (store.writer().unwrap(), index.follower().unwrap());
    let mut chain = Chain::new();
    let (_, [a, b]) = fill(&mut w, &mut f, &index, &mut chain, 200, 10);
    let mut ranker = ranker(&index);
    assert_eq!(index.pair(a, b, &mut Edges::new()), 200);
    assert_eq!(top(&index, a, b, a, 0), [], "nothing ranked before a pass");
    assert_eq!(ranker.pass(Instant::now()), 1);
    let report = ledger.report();
    assert_eq!(
        report.part(RANKS.name).unwrap().oldest_slots,
        Some(0),
        "ranked now"
    );
    let mut differ = 0;
    for input in [a, b] {
        let mut first = Vec::new();
        for band in 0..RANK_AMOUNTS.len() as u8 {
            let want = best(&index, a, b, input, RANK_AMOUNTS[usize::from(band)]);
            assert_eq!(want.len(), TOP);
            assert_eq!(
                top(&index, a, b, input, band),
                want,
                "{input:?} band {band}"
            );
            assert_eq!(top(&index, b, a, input, band), want, "named the other way");
            first.push(want[0]);
        }
        first.dedup();
        differ += first.len();
    }
    assert!(differ > 2, "which pays most changes with the amount");
    assert_eq!(top(&index, a, b, a, RANK_AMOUNTS.len() as u8), []);
    assert_eq!(top(&index, a, a, a, 0), []);
    assert_eq!(index.rank_missed(), 0);
    let report = ledger.report();
    let part = report.part(RANKS.name).unwrap();
    assert_eq!((part.entries, part.bytes), (1, RANKS_BYTES));
    #[cfg(target_pointer_width = "64")]
    assert_eq!(RANKS_BYTES, 776, "a pair's ranks, as laid out");
}

/// **The ranks are kept, not priced on ask**: a pool made the best of
/// every rung is not in the ranks until the ranker's next pass for the
/// pair, which waits [`RANK_EVERY`], or none after a settle; meanwhile a
/// reader asks for a check, once its slots passed, and the ranker makes it
/// and counts the miss. A pair under [`RANKED`] pools loses its ranks at the next pass; and past their bound
/// the ranks read least lately go first, counted, while the newest pair is
/// ranked (red: a pair ranked again before its time; a miss not counted).
#[test]
fn the_ranks_are_kept_and_a_miss_is_counted() {
    let (store, index, ledger) = parts(RANKS_BYTES);
    let (mut w, mut f) = (store.writer().unwrap(), index.follower().unwrap());
    let mut chain = Chain::new();
    let (specs, [a, b]) = fill(&mut w, &mut f, &index, &mut chain, 30, 10);
    let mut ranker = ranker(&index);
    let t0 = Instant::now();
    assert_eq!(ranker.pass(t0), 1);
    let ranked = top(&index, a, b, a, 3);
    // A pool out of the rank made the deepest and the cheapest.
    let out = specs
        .iter()
        .find(|s| !ranked.contains(&id_of(&index, a, b, &s.key).unwrap()))
        .unwrap();
    // First dear and shallow: the best of the low rungs alone. What is
    // checked is the rung and the way the reader read.
    let shallow = VaultsSpec {
        reserves: [1 << 30, 1 << 34],
        ..out.fee(0)
    };
    shallow.put(&mut chain);
    feed(&mut w, &mut f, &chain, &accounts(&shallow), 11);
    assert_ne!(best(&index, a, b, a, RANK_AMOUNTS[3]), ranked);
    let mut slot = 11;
    for (rung, missed) in [(9, 0), (3, 1)] {
        slot += 64;
        feed(&mut w, &mut f, &chain, &[], slot);
        top(&index, a, b, a, rung);
        assert_eq!(ranker.pass(t0 + Duration::from_millis(50)), 0, "too soon");
        assert_eq!(index.rank_missed(), missed, "rung {rung}");
    }
    let spec = VaultsSpec {
        reserves: [1 << 60, 1 << 62],
        ..out.fee(0)
    };
    spec.put(&mut chain);
    feed(&mut w, &mut f, &chain, &accounts(&spec), slot + 20);
    let mut want = best(&index, a, b, a, RANK_AMOUNTS[3]);
    assert_ne!(want, ranked);
    assert_eq!(ranker.pass(t0 + Duration::from_millis(100)), 0, "too soon");
    assert_eq!(top(&index, a, b, a, 3), ranked, "kept");
    // A reader's check, the pair's slots passed: asked for, and made by
    // the ranker, the miss counted on the rank the reader read though
    // another was read after it, and once.
    feed(&mut w, &mut f, &chain, &[], slot + 64);
    assert_eq!(top(&index, a, b, a, 3), ranked);
    top(&index, a, b, b, 5);
    assert_eq!(index.rank_missed(), 1, "a reader prices nothing");
    assert_eq!(ranker.pass(t0 + Duration::from_millis(200)), 0, "too soon");
    assert_eq!(index.rank_missed(), 2);
    assert_eq!(ranker.pass(t0 + Duration::from_millis(210)), 0, "too soon");
    assert_eq!(index.rank_missed(), 2, "once asked");
    assert_eq!(top(&index, a, b, a, 3), ranked);
    assert_eq!(ranker.pass(t0 + Duration::from_millis(220)), 0, "too soon");
    assert_eq!(index.rank_missed(), 2, "once in its slots");
    // Asked again its slots later, and its pair ranked again by the same
    // pass: checked as it was read, before it is made again.
    feed(&mut w, &mut f, &chain, &[], slot + 2 * 64);
    assert_eq!(top(&index, a, b, a, 3), ranked);
    assert_eq!(ranker.pass(t0 + RANK_EVERY), 1);
    assert_eq!(index.rank_missed(), 3);
    assert_eq!(top(&index, a, b, a, 3), want, "ranked again");
    // Settled: at once.
    let spec = VaultsSpec {
        reserves: [1, 1],
        ..spec
    };
    spec.put(&mut chain);
    feed(&mut w, &mut f, &chain, &accounts(&spec), slot + 200);
    index.settle();
    assert_eq!(ranker.pass(t0 + RANK_EVERY + Duration::from_millis(1)), 1);
    want = best(&index, a, b, a, RANK_AMOUNTS[3]);
    assert_eq!(top(&index, a, b, a, 3), want);
    // A second pair of many pools, ranks for one only: the one read
    // least lately goes.
    let (c, d) = (address("ranked mint c"), address("ranked mint d"));
    let more: Vec<VaultsSpec> = (0..RANKED as u64).map(|i| pool(1_000 + i, c, d)).collect();
    let mut keys = Vec::new();
    for spec in &more {
        spec.put(&mut chain);
        keys.extend(accounts(spec));
    }
    feed(&mut w, &mut f, &chain, &keys, slot + 300);
    let (ic, id) = (index.mint(&c).unwrap(), index.mint(&d).unwrap());
    assert_eq!(ranker.pass(t0 + 3 * RANK_EVERY), 1);
    let report = ledger.report();
    let part = report.part(RANKS.name).unwrap();
    assert_eq!((part.entries, part.evicted), (1, 1));
    assert_eq!(top(&index, ic, id, ic, 3).len(), TOP, "the newest kept");
    assert_eq!(
        top(&index, a, b, a, 3),
        [],
        "the one read least lately let go"
    );
    // Fewer than RANKED: its ranks go.
    for spec in &more[..2] {
        chain.gone(spec.key);
    }
    feed(
        &mut w,
        &mut f,
        &chain,
        &[more[0].key, more[1].key],
        slot + 400,
    );
    assert!(index.pair(ic, id, &mut Edges::new()) < RANKED);
    ranker.pass(t0 + 4 * RANK_EVERY);
    assert_eq!(top(&index, ic, id, ic, 3), []);
    let report = ledger.report();
    assert_eq!(report.part(RANKS.name).unwrap().entries, 0);
}

/// **A pool a search would not price is in no rank**: of a pair of
/// thirty-one pools, the one that pays most for the pair's first mint at
/// every amount, by far, is behind the gate (its accounts older than a
/// hole whose repair runs), the others written since. No rank holds it,
/// either way (red: a pool of any status ranked, the one behind the gate
/// first).
#[test]
fn a_pool_behind_the_gate_is_in_no_rank() {
    let (store, index, _) = parts(16 << 20);
    let (mut w, mut f) = (store.writer().unwrap(), index.follower().unwrap());
    let mut chain = Chain::new();
    let (a, b) = (address("ranked mint a"), address("ranked mint b"));
    let gated = VaultsSpec::new(
        address("ranked behind the gate"),
        a,
        b,
        [100_000_000_000_000_000, 200_000_000_000_000_000],
    )
    .fee(0);
    gated.put(&mut chain);
    let (specs, [ia, ib]) = fill(&mut w, &mut f, &index, &mut chain, 30, 10);
    feed(&mut w, &mut f, &chain, &accounts(&gated), 10);
    w.gap(&Gap {
        last: 10,
        resume: 20,
        cause: GapCause::Detached,
    });
    // Every other pool and the mints written since the hole.
    let keys: Vec<Address> = specs.iter().flat_map(accounts).collect();
    feed(&mut w, &mut f, &chain, &keys, 30);
    let at = id_of(&index, ia, ib, &gated.key).unwrap();
    assert_eq!(*index.pool(at).unwrap().held().status, Status::Gated);
    let others = id_of(&index, ia, ib, &specs[0].key).unwrap();
    assert_eq!(*index.pool(others).unwrap().held().status, Status::Trades);
    let mut ranker = ranker(&index);
    assert_eq!(ranker.pass(Instant::now()), 1);
    for band in 0..RANK_AMOUNTS.len() as u8 {
        let amount = RANK_AMOUNTS[usize::from(band)];
        assert_eq!(best(&index, ia, ib, ia, amount)[0], at, "it pays most");
        for input in [ia, ib] {
            let rank = top(&index, ia, ib, input, band);
            assert!(
                !rank.is_empty() && !rank.contains(&at),
                "band {band}: {rank:?}"
            );
        }
    }
}

/// **A hole repaired within a longer repair gives back the pools read past
/// the first hole's end**: those written since trade and are ranked again,
/// though none was published again; the one written before it stays behind
/// the gate until the whole repair is done. Red: every pool behind the gate
/// until then.
#[test]
fn a_hole_repaired_within_a_repair_gives_back_the_pools_already_read() {
    let (store, index, _) = parts(16 << 20);
    let (mut w, mut f) = (store.writer().unwrap(), index.follower().unwrap());
    let mut chain = Chain::new();
    let (a, b) = (address("ranked mint a"), address("ranked mint b"));
    let gated = VaultsSpec::new(
        address("ranked behind the gate"),
        a,
        b,
        [100_000_000_000_000_000, 200_000_000_000_000_000],
    )
    .fee(0);
    gated.put(&mut chain);
    let (specs, [ia, ib]) = fill(&mut w, &mut f, &index, &mut chain, 30, 10);
    feed(&mut w, &mut f, &chain, &accounts(&gated), 10);
    let hole = |last, resume| Gap {
        last,
        resume,
        cause: GapCause::Detached,
    };
    w.gap(&hole(10, 20));
    let keys: Vec<Address> = specs.iter().flat_map(accounts).collect();
    feed(&mut w, &mut f, &chain, &keys, 30);
    let at = id_of(&index, ia, ib, &gated.key).unwrap();
    let other = id_of(&index, ia, ib, &specs[0].key).unwrap();
    let status = |at| Status::clone(index.pool(at).unwrap().held().status);
    w.gap(&hole(30, 40));
    f.boundary(&mut w);
    assert_eq!([status(at), status(other)], [Status::Gated, Status::Gated]);
    let mut ranker = ranker(&index);
    ranker.pass(Instant::now());
    assert!(top(&index, ia, ib, ia, 0).is_empty());
    // The second hole's blocks read, the first's reread still on.
    w.repaired_past(20);
    f.boundary(&mut w);
    assert_eq!([status(at), status(other)], [Status::Gated, Status::Trades]);
    assert_eq!(ranker.pass(Instant::now()), 1, "ranked again");
    let rank = top(&index, ia, ib, ia, 0);
    assert!(!rank.is_empty() && !rank.contains(&at), "{rank:?}");
    w.repaired(40);
    f.boundary(&mut w);
    assert_eq!(status(at), Status::Trades);
}

/// **A pair ranked while a pool was behind the gate is ranked again when
/// the gate lifts**, though no pool of it was published again: a repair
/// done (a restart's, by its blocks) lifts the gate on every pool at once.
/// The pool that pays most is in the ranks at the ranker's next pass. Red:
/// the pair's number not moved by the repair (the pass ranks nothing, and
/// the ranks leave the pool out until one of the pair's pools is written).
#[test]
fn a_pair_is_ranked_again_when_the_gate_lifts() {
    let (store, index, _) = parts(16 << 20);
    let (mut w, mut f) = (store.writer().unwrap(), index.follower().unwrap());
    let mut chain = Chain::new();
    let (a, b) = (address("ranked mint a"), address("ranked mint b"));
    let gated = VaultsSpec::new(
        address("ranked behind the gate"),
        a,
        b,
        [100_000_000_000_000_000, 200_000_000_000_000_000],
    )
    .fee(0);
    gated.put(&mut chain);
    let (specs, [ia, ib]) = fill(&mut w, &mut f, &index, &mut chain, 30, 10);
    feed(&mut w, &mut f, &chain, &accounts(&gated), 10);
    w.gap(&Gap {
        last: 10,
        resume: 20,
        cause: GapCause::Detached,
    });
    let keys: Vec<Address> = specs.iter().flat_map(accounts).collect();
    feed(&mut w, &mut f, &chain, &keys, 30);
    let at = id_of(&index, ia, ib, &gated.key).unwrap();
    let mut ranker = ranker(&index);
    assert_eq!(ranker.pass(Instant::now()), 1);
    assert!(!top(&index, ia, ib, ia, 0).contains(&at));
    // The repair is done, the gated pool not written again.
    w.repaired(30);
    f.boundary(&mut w);
    assert_eq!(*index.pool(at).unwrap().held().status, Status::Trades);
    assert_eq!(ranker.pass(Instant::now()), 1, "ranked again");
    for band in 0..RANK_AMOUNTS.len() as u8 {
        let amount = RANK_AMOUNTS[usize::from(band)];
        assert_eq!(best(&index, ia, ib, ia, amount)[0], at, "it pays most");
        assert_eq!(top(&index, ia, ib, ia, band)[0], at, "band {band}");
    }
}
