//! **The memory of the whole**, held: the store, the index, the notes
//! and the writer's loop on one ledger (`dad_perf::router::memory`).
//!
//! - A whole filled with curves to its bound, and turned over once,
//!   admits the next one, and its coin is quoted on its first request,
//!   its curve from memory; the tier's parts together stay under its
//!   bound wherever the loop has swept.
//! - A snapshot of a store filled to its bound, loaded again, stops at
//!   90 % and leaves a store that admits a new pool, and quotes it.
//! - A quote through the newest curve of a whole at its bound allocates
//!   nothing.
//! - The soak: ten times more curves than the state tier
//!   holds, one coin in eight asked for: no part refusing and every coin
//!   asked quoted. The addresses the index keeps of the pools forgotten
//!   take a sixteenth of the tier at the most, so the pools that left do
//!   not fill the tier the pools held are in.
//! - The soak at fifteen times, one coin in 128: every coin asked quoted.
//!   A forgotten pool's place is given back, so the index's tables and
//!   the store's table of units stay as long as the most pools held at
//!   once; and the store gives back the chunks of rows no row holds, and
//!   halves a table of keys under 1/8 full, so that what `store.rows`
//!   counts follows the rows held and not the 8,192 small accounts of the
//!   first fill. Red before (`dad-store`'s chunks never given back): 1.7
//!   MiB of this tier's 2 MiB held by the rows' structures with a
//!   thousand rows held and seven thousand places free, what is fresh
//!   under 3 % of the tier, and coin 120,703's curve forgotten in the
//!   slot it was written in before it was asked ("the first unanswered
//!   Some((120703, \"NoRoute\"))").
//! - `#[ignore]`, the same at a hundred times: green, and
//!   five minutes and more of an unoptimized build, too long for every
//!   run; with its command, `cargo test --manifest-path perf/Cargo.toml
//!   --test router_memory -- --ignored a_hundred_times`.
//! - `#[ignore]`: **resident under the limit after churn**, at the limit
//!   `DAD_PERF_MEMORY_GB` says, with its command
//!   (see [`resident_stays_under_the_limit_after_churn`]).
//!
//! The tests' wholes are small: a state tier of a mebibyte or two, a
//! filler taking the rest of a GiB's budget, where a router refuses to
//! start under 8 MiB (`dad_store::STATE_LEAST`).

#![forbid(unsafe_code)]

use dad_budget::{Limit, GIB};
use dad_perf::ops::{Counts, Op};
use dad_perf::router::memory;
use dad_perf::router::memory::{
    churn, coin, dollar_pool, mix_account, mix_key, mix_mean, mix_of, part_lines, past_bounds,
    pool_accounts, Churn, Shape, Whole, MIX,
};
use dad_store::{Got, CUTOFF_LEAST};
use dad_testkit::curve::CurveSpec;
use dad_token::address::WRAPPED_SOL_MINT;

/// A whole whose state tier holds `state` bytes, its derived memo and
/// notes 16 and 64 KiB, of four shards.
fn small(state: u64) -> Shape {
    Shape {
        limit: Limit::from_bytes(GIB).unwrap(),
        state: Some(state),
        derived: Some(16 << 10),
        notes: Some(64 << 10),
        shards: 4,
    }
}

/// What a curve weighs in the store, at least: its row and its bytes.
const CURVE_BYTES: u64 = 88 + 43 + 16;
/// The curves of a slot: few enough that a store of two mebibytes holds
/// hundreds of slots of them, over the least cutoff that is not red
/// (`memory_cap_too_small`, [`CUTOFF_LEAST`]); a store turned over in
/// fewer slots forgets what is as fresh as what it admits. A curve is
/// counted at its row and bytes in the store, and at its place and entry
/// in the index (`dad_index::POOL_BYTES`), where the places the index
/// has room for stay counted once made: once the index counted them,
/// sixteen a slot filled two mebibytes in under 150 slots, and eight left
/// the soak at fifteen times at 91.
const PER_SLOT: u64 = 4;
/// The store forgot nothing fresher than the least cutoff: the limit is
/// not too small for what the feed brings.
fn cutoff_is_not_red(w: &Whole) {
    let cutoff = w.store.cutoff().expect("the store forgot");
    assert!(
        cutoff >= CUTOFF_LEAST,
        "cutoff {cutoff} slots\n{}",
        part_lines(&w.report())
    );
}

/// **The tier's parts together are at most its bound**: the ledger's
/// sum of every state part, a place let go among them, against the
/// tier's bound.
fn tier_is_under(w: &Whole, at: &str) {
    let m = w.report().memory;
    assert!(
        m.state_bytes <= m.state_bound,
        "{at}: the tier holds {} of {}",
        m.state_bytes,
        m.state_bound
    );
}

/// What a run of curves did: the coins asked whose request was not
/// answered, the first of them.
#[derive(Debug, Default)]
struct Ran {
    unanswered: u64,
    first: Option<(u64, String)>,
}

/// Writes the curves of coins `from..to`, [`PER_SLOT`] a slot, the coin
/// of one in `ask` asked for on the way (none where 0); where `held`, the
/// tier's parts held under its bound every 256 curves, once the loop has
/// applied them and swept after the last (between an event and its
/// sweep, a table the index grows for it may pass the bound).
fn curves(w: &mut Whole, from: u64, to: u64, ask: u64, held: bool) -> Ran {
    let mut ran = Ran::default();
    for n in from..to {
        let spec = CurveSpec::new(coin(n));
        w.write(spec.key(), spec.account());
        if n % PER_SLOT == PER_SLOT - 1 {
            w.next_slot();
        }
        if held && n % 256 == 255 {
            w.settle();
            tier_is_under(w, &format!("curve {n}"));
        }
        if ask != 0 && n % ask == ask - 1 {
            let asked = w.request(WRAPPED_SOL_MINT, coin(n), 1_000_000, 1, 2);
            if let Err(e) = asked.answer {
                ran.unanswered += 1;
                ran.first.get_or_insert((n, format!("{e:?}")));
            }
        }
    }
    w.settle();
    ran
}

/// **The newest coin, quoted on its first request**: its curve, which
/// the feed wrote last, held and opened from the store, never read; at
/// most its mint read, in one round.
fn newest_is_quoted(w: &mut Whole, n: u64) {
    let spec = CurveSpec::new(coin(n));
    w.write(spec.key(), spec.account());
    w.settle();
    assert!(
        matches!(w.got(&spec.key()), Got::Present(..)),
        "the newest curve is admitted"
    );
    let asked = w.request(WRAPPED_SOL_MINT, coin(n), 1_000_000, 1, 2);
    let answer = asked.answer.as_ref().expect("the newest coin is quoted");
    assert_eq!(answer.routes[0].steps[0].pool, spec.key());
    assert!(!asked.read.contains(&spec.key()), "its curve from memory");
    assert!(asked.rounds <= 1, "{asked:?}");
}

/// **The soak: a wall at twice the cap.** `turns` times more
/// curves than the store's state tier holds, the coin of one in `ask`
/// asked for (its curve opened, its mint read, its coin in the derived
/// memo): no part of the ledger refused anything or is past its bound,
/// every coin asked was quoted, the store and the memo forgot to stay
/// there, and the newest coin is quoted on its first request.
fn soak(ask: u64, turns: u64) {
    let mut w = Whole::new(small(2 << 20), None);
    // What the store holds of curves: those written until it forgets.
    let mut held = 0;
    let mut ran = Ran::default();
    while w.report().part("store.rows").unwrap().evicted == 0 {
        let r = curves(&mut w, held, held + 256, ask, false);
        ran.unanswered += r.unanswered;
        ran.first = ran.first.or(r.first);
        held += 256;
    }
    let many = held * (1 + turns);
    let r = curves(&mut w, held, many, ask, false);
    ran.unanswered += r.unanswered;
    ran.first = ran.first.or(r.first);
    let report = w.report();
    assert_eq!(
        (past_bounds(&report), ran.unanswered),
        (Vec::<String>::new(), 0),
        "{} curves, one coin in {ask} asked; the first unanswered {:?}\n{}",
        many,
        ran.first,
        part_lines(&report)
    );
    newest_is_quoted(&mut w, many);
    cutoff_is_not_red(&w);
    tier_is_under(&w, "the end");
    for part in ["store.rows", "index.derived"] {
        let p = report.part(part).unwrap();
        assert!(
            p.evicted > 0,
            "{part} forgot nothing:\n{}",
            part_lines(&report)
        );
    }
    w.stop();
}

/// The soak at fifteen times what the store holds, one coin in 128,
/// each coin asked quoted (see the [module](self)). Red with the chunks
/// of rows never given back, when the index counted none of its entries
/// and the store held 8,192 curves: the first unanswered coin 120,703,
/// its curve forgotten in the slot it was written in.
#[test]
fn fifteen_times_more_curves_than_any_bound_one_coin_in_128_asked() {
    soak(128, 15);
}

/// The soak at a hundred times what the store holds, one coin in 128,
/// each coin asked quoted (red as the one at fifteen times, from the
/// same coin).
#[test]
#[ignore = "green, and five minutes and more unoptimized: the soak at fifteen times runs"]
fn a_hundred_times_more_curves_than_any_bound_one_coin_in_128_asked() {
    soak(128, 100);
}

/// The soak at ten times what the store holds, one coin in eight, each
/// coin asked quoted (red with the addresses kept of pools forgotten
/// bounded by their count alone, which fill the tier:
/// "the first unanswered Some((34319, \"NoRoute\"))", the store left
/// with two rows).
#[test]
fn ten_times_more_curves_than_any_bound_one_coin_in_eight_asked() {
    soak(8, 10);
}

/// **A whole filled with curves admits the next, and quotes it.** The
/// curves the feed brings fill the store until it forgets, then as many
/// again; the next one is held, and its coin, never asked for, is quoted
/// on its first request from the curve in memory. The tier's parts
/// together are under its bound every 256 curves, the loop settled.
///
/// Red: the store's admission returning when the write does not fit,
/// instead of forgetting first ("the newest curve is admitted"); a free
/// place counted as room (the tier past its bound).
#[test]
fn filled_with_curves_it_admits_the_next_and_quotes_its_coin_first_time() {
    let mut w = Whole::new(small(2 << 20), None);
    let mut n = 0;
    while w.report().part("store.rows").unwrap().evicted == 0 {
        curves(&mut w, n, n + 1_024, 0, true);
        n += 1_024;
        assert!(n < 1 << 20, "the store never forgot");
    }
    // As many again: the store turned over once.
    curves(&mut w, n, 2 * n, 0, true);
    newest_is_quoted(&mut w, 2 * n);
    cutoff_is_not_red(&w);
    assert_eq!(past_bounds(&w.report()), Vec::<String>::new());
    w.stop();
}

/// **A snapshot written at the bound and loaded again admits a new
/// pool.** A whole is filled with pools of vaults, then accounts of 2,000
/// bytes until the store forgets, then 64 curves; it is saved. A whole of
/// half its bound loaded from the file takes accounts until what they add
/// would pass 90 % of its bound, and leaves the rest out: the load stops
/// at 90 %. The feed then brings three times its bound in curves, and a
/// new pool of vaults: the store forgets everything it loaded (as fresh as
/// when it was saved, the least fresh it holds) to admit them,
/// the new pool and the newest coin are quoted, no part is past its bound
/// or refused anything, and the tier's parts together are under it.
///
/// Red: a load that fills to 100 % ("the load stops at 90 %"); a load
/// that stamps what it puts as fresh as the head ("the new pool" not
/// admitted); the store's admission returning instead of forgetting
/// first.
#[test]
fn a_snapshot_written_at_the_bound_and_loaded_again_admits_a_new_pool() {
    let state = 2 << 20;
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("router_memory_snapshot");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("store.snap");
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(dir.join("store.snap.prev"));

    // Saved from a store of twice the bound: what a store holds beside
    // its accounts' bytes (rows, tables, the index) is not in the file.
    let mut w = Whole::new(small(2 * state), None);
    for n in 0..64 {
        for (key, account) in pool_accounts(&dollar_pool(&coin(1 << 30 | n))) {
            w.write(key, account);
        }
    }
    let large = [(2_000usize, 1u32)];
    let mut n = 0u64;
    while w.report().part("store.rows").unwrap().evicted == 0 {
        for _ in 0..PER_SLOT {
            let slot = w.slot();
            w.write(mix_key(n), mix_account(n, slot, &large));
            n += 1;
        }
        w.next_slot();
        if n.is_multiple_of(1_024) {
            w.settle();
        }
        assert!(n < 1 << 16, "the store never forgot");
    }
    curves(&mut w, 1 << 29, (1 << 29) + 64, 0, false);
    let written: Vec<_> = (0..n)
        .map(mix_key)
        .chain((0..64u64).map(|n| CurveSpec::new(coin(1 << 29 | n)).key()))
        .collect();
    let saved = w.save(&path).unwrap();
    assert!(saved.accounts > 0, "{saved:?}");
    w.stop();

    let mut w = Whole::new(small(state), Some(&path));
    let loaded = w.loaded.expect("a load");
    let report = w.report();
    assert!(
        loaded.accounts > 0 && loaded.no_room.records > 0,
        "the load took some and left the rest out: {loaded:?}"
    );
    assert!(
        w.held_at_load * 10 <= report.memory.state_bound * 9,
        "the load stops at 90 %: {} of {}",
        w.held_at_load,
        report.memory.state_bound
    );
    let before = report.part("store.rows").unwrap().evicted;
    // What the load took of what was written.
    let taken: Vec<_> = written
        .iter()
        .filter(|key| matches!(w.got(key), Got::Present(..)))
        .collect();
    assert!(!taken.is_empty(), "the load took some of what was written");

    let from = 1 << 20;
    curves(&mut w, from, from + 3 * state / CURVE_BYTES, 0, true);
    let spec = dollar_pool(&coin(1 << 31));
    for (key, account) in pool_accounts(&spec) {
        w.write(key, account);
    }
    w.settle();
    assert!(matches!(w.got(&spec.key), Got::Present(..)), "the new pool");
    let asked = w.request(WRAPPED_SOL_MINT, coin(1 << 31), 1_000_000, 2, 2);
    asked.answer.expect("the new pool quoted");
    newest_is_quoted(&mut w, 1 << 32);
    cutoff_is_not_red(&w);
    tier_is_under(&w, "the end");
    let report = w.report();
    assert!(report.part("store.rows").unwrap().evicted > before);
    for key in &taken {
        assert!(
            matches!(w.got(key), Got::NotHeld),
            "what was loaded is as fresh as when it was saved, and went first"
        );
    }
    assert_eq!(past_bounds(&report), Vec::<String>::new());
    w.stop();
}

/// A whole's figures, as a line.
fn gib(bytes: u64) -> String {
    format!("{:.3} GiB", bytes as f64 / GIB as f64)
}

/// **Resident under the limit after churn**: a whole
/// at the limit `DAD_PERF_MEMORY_GB` (4 by default), filled with pools,
/// curves and accounts of the mix `DAD_PERF_MIX` (`length:count,...`,
/// [`MIX`] by default) until the store forgets, then turned over
/// `DAD_PERF_TURNS` times (3) what it holds, a third of the writes new
/// addresses, one writer and `DAD_PERF_READERS` (16) readers; the
/// kernel's figure fed to the ledger once a second. Held: the kernel's
/// high-water mark of the process under the limit; every part within its
/// bound; the newest coin quoted; the readers quoted, and 999 quotes in a
/// thousand at least were answered (the runs read 9,998 in 10,000), the
/// kernel's figure cutting nothing; every pool and curve opened still
/// held at the end; the store forgot at least as many rows as the
/// turnover wrote new addresses.
///
/// Red: the pools opened before the accounts of the mix (all forgotten
/// before the readers start: 26 % answered at 1.5 GiB, none at 6 GiB).
///
/// ```text
/// DAD_PERF_MEMORY_GB=4 cargo test --release --test router_memory -- \
///     --ignored --nocapture resident
/// ```
///
/// With `DAD_PERF_CUT` set, the run is one where the kernel's figure must
/// act (a small limit, where the process holds more than 1.38 times what
/// is counted): the state tier's bound was cut, and what the process
/// holds at the end is under the limit, as its high-water mark is. The
/// store forgot for the cut, pools' accounts among them, and 990 quotes
/// in a thousand at least were answered (the run at 1.5 GiB read 99.860 %,
/// 78,291,634 of 78,401,225). Which of the two a run is held to is what
/// it declares, never what happened in it: a run that does not declare
/// the cut and is cut fails.
///
/// The allocator is the system's (the counting allocator hands every
/// call to it); with `LD_PRELOAD` set to another's shared library, that
/// one's.
#[test]
#[ignore = "the machine's: fills its limit, minutes"]
fn resident_stays_under_the_limit_after_churn() {
    let var = |name: &str, default: &str| std::env::var(name).unwrap_or(default.to_string());
    let gb = var("DAD_PERF_MEMORY_GB", "4");
    let limit = Limit::parse("DAD_PERF_MEMORY_GB", &gb).unwrap();
    let mix = match std::env::var("DAD_PERF_MIX") {
        Ok(text) => mix_of(&text).expect("DAD_PERF_MIX is length:count,..."),
        Err(_) => MIX.to_vec(),
    };
    let readers: usize = var("DAD_PERF_READERS", "16").parse().unwrap();
    let turns: u64 = var("DAD_PERF_TURNS", "3").parse().unwrap();
    let c = Churn {
        limit,
        mix,
        readers,
        pools: 20_000,
        curves: 100_000,
        turns,
    };
    let seen = churn(&c);
    let preload = std::env::var("LD_PRELOAD").unwrap_or_default();
    println!(
        "limit {gb} GiB ({}), budget {}, readers {readers}, turns {turns}, mix mean {} bytes, \
         LD_PRELOAD {preload:?}",
        gib(limit.bytes()),
        gib(limit.budget()),
        mix_mean(&c.mix)
    );
    let [a, r, h] = seen.filled;
    println!(
        "filled: {} accounts, accounted {}, resident {} ({:.3} of accounted), high-water {}",
        seen.accounts,
        gib(a),
        gib(r),
        r as f64 / a.max(1) as f64,
        gib(h)
    );
    let [a, r, h] = seen.churned;
    println!(
        "churned: {} writes, {} quotes ({} answered), {} reads, accounted {}, resident {} ({:.3} of accounted), \
         high-water {} ({:.3} of the limit), most read {}, {:.0} s",
        seen.writes,
        seen.quotes,
        seen.answered,
        seen.reads,
        gib(a),
        gib(r),
        r as f64 / a.max(1) as f64,
        gib(h),
        h as f64 / limit.bytes() as f64,
        gib(seen.most),
        seen.seconds
    );
    println!(
        "turnover: {} new addresses, {} rows forgotten; pools held {} of {}; the most the \
         kernel's figure cut the state tier by {}",
        seen.new_addresses,
        seen.forgot,
        seen.pools_held,
        c.pools + c.curves,
        gib(seen.cut)
    );
    print!("{}", seen.report);
    assert!(
        seen.newest,
        "the newest coin is quoted on its first request"
    );
    assert_eq!(seen.past, Vec::<String>::new());
    // The readers were answered, the pools asked for stayed held, and the
    // turnover was applied. Where the kernel's figure cuts the bound, the
    // store forgets what it held for it, pools' accounts among them: a
    // quote from memory is not answered until its pool is had again. Only
    // a run declared as one that must cut (`DAD_PERF_CUT`) is held to the
    // lower share, and any other must not have been cut.
    let cuts = std::env::var("DAD_PERF_CUT").is_ok();
    let least = if cuts { 990 } else { 999 };
    assert!(
        cuts || seen.cut == 0,
        "the kernel's figure cut the bound by {} in a run not declared to cut",
        gib(seen.cut)
    );
    assert!(
        seen.quotes > 0 && seen.answered * 1_000 >= seen.quotes * least,
        "{} of {} quotes answered",
        seen.answered,
        seen.quotes
    );
    assert!(
        seen.pools_held >= c.pools + c.curves,
        "{} pools held of {}",
        seen.pools_held,
        c.pools + c.curves
    );
    assert!(
        seen.new_addresses > 0 && seen.forgot >= seen.new_addresses,
        "{} rows forgotten for {} new addresses",
        seen.forgot,
        seen.new_addresses
    );
    assert!(
        h < limit.bytes(),
        "resident {} past the limit {}",
        gib(h),
        gib(limit.bytes())
    );
    // Where the run is one the kernel's figure must cut (`DAD_PERF_CUT`):
    // it did, and what the process holds at the end is under the limit.
    if cuts {
        assert!(seen.cut > 0, "the kernel's figure never cut the bound");
        assert!(
            r < limit.bytes(),
            "resident ends at {}, over {}",
            gib(r),
            gib(limit.bytes())
        );
    }
}

/// **A quote through the newest curve of a whole at its bound allocates
/// nothing and derives nothing**: the store made room for its curve by
/// forgetting, and a request opened it; from then on a quote is memory
/// alone. (Its reads are the index's, not those of the accounts the count
/// hands a call: the count's reads are 0 by construction.)
///
/// Red: the quote given a scratch of its own each time.
#[test]
fn a_quote_at_the_bound_allocates_nothing() {
    let mut ops: Vec<Op> = Vec::new();
    memory::ops(&mut ops).expect("the memory's operations");
    let names: Vec<&str> = ops.iter().map(|op| op.name.as_str()).collect();
    assert_eq!(names, ["memory.quote.at_bound"]);
    let none = Counts {
        allocations: 0,
        bytes: 0,
        reads: 0,
        derivations: 0,
    };
    assert_eq!(ops[0].counts(), none);
}
