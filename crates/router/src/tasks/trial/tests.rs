//! The rules of the proof, on cases made by hand. The whole of it, on the
//! venues' real programs, is `conformance/tests/own_proof.rs`.

use dad_search::route::VenueSet;

use super::*;

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

fn trade(pool: u8, wallet: u8, buy: bool) -> Trade {
    let (base, quote) = (key(201), key(202));
    let (input, output) = if buy { (quote, base) } else { (base, quote) };
    Trade {
        wallet: key(wallet),
        pool: key(pool),
        input,
        amount_in: 1_000_000,
        output,
        amount_out: 900_000,
        buy,
        shows: true,
    }
}

fn case() -> Case {
    Case::new(0, vec![(key(200), [1; 32], 100)], None)
}

/// `n` trades judged exact, on the pools from 1 to `pools`, each side.
fn priced(case: &mut Case, n: u8, pools: u8) {
    for i in 0..n {
        let t = trade(1 + i % pools, 50 + i, i % 2 == 0);
        case.told(Some(t), t.pool, Price::Held);
    }
}

fn all_run(case: &mut Case, pool: u8) {
    for form in 0..4 {
        case.tried(&trade(pool, 60, true), form, Did::Ran);
    }
}

/// **A pool is in only with a fill of each side judged exact and our four
/// swaps run on it**, and the venue is served only once its prices are shown too.
#[test]
fn a_pool_comes_in_by_its_own_fill_and_our_four_swaps() {
    let mut c = case();
    all_run(&mut c, 1);
    assert!(c.shown.is_empty(), "no fill on it was judged");
    c.told(Some(trade(1, 9, true)), key(1), Price::Unjudged);
    assert!(c.shown.is_empty(), "nor is one not judged");
    c.told(Some(trade(1, 9, true)), key(1), Price::Held);
    assert!(c.shown.is_empty(), "nor is a buy a sell");
    c.told(Some(trade(1, 9, false)), key(1), Price::Held);
    assert!(c.shown.contains(&key(1)));
    assert!(!c.proved(), "one price shows nothing of the build");

    for form in 0..3 {
        c.told(Some(trade(2, 9, true)), key(2), Price::Held);
        c.told(Some(trade(2, 9, false)), key(2), Price::Held);
        c.tried(&trade(2, 9, true), form, Did::Ran);
        assert!(!c.shown.contains(&key(2)), "{form}");
    }
    priced(&mut c, 20, 3);
    assert!(c.proved());
    assert_eq!(c.shown, BTreeSet::from([key(1)]), "the others are not in");
}

/// **A trade whose rounding hides the fee shows nothing**: exact on any
/// build, it neither shows the prices nor brings a pool in, and a wrong one
/// refuses all the same (red: any exact fill counted).
#[test]
fn a_fill_that_hides_the_price_shows_none_and_refuses_a_wrong_one() {
    let hides = |buy| Trade {
        shows: false,
        ..trade(1, 9, buy)
    };
    let mut c = case();
    all_run(&mut c, 1);
    for i in 0..2 * FILLS {
        c.told(Some(hides(i % 2 == 0)), key(1), Price::Held);
        c.told(None, key(1), Price::Held);
    }
    assert!(!c.priced && c.shown.is_empty() && c.trades.is_empty());
    for buy in [true, false] {
        c.told(Some(trade(1, 9, buy)), key(1), Price::Held);
    }
    assert!(c.shown.contains(&key(1)));
    let wrong = Price::Wrong("quoted 5 and filled 4".into());
    c.told(Some(hides(true)), key(1), wrong);
    assert!(c.refused().is_some());
}

/// The prices asked for: [`FILLS`], [`FILLS_A_SIDE`] of each side.
#[test]
fn the_prices_are_shown_by_enough_fills_of_both_sides() {
    let mut c = case();
    priced(&mut c, 19, 3);
    assert!(!c.priced);
    priced(&mut c, 1, 3);
    assert!(c.priced);

    let mut c = case();
    for i in 0..40 {
        let t = trade(1 + i % 3, 50 + i, true);
        c.told(Some(t), t.pool, Price::Held);
    }
    assert!(!c.priced, "no sell");
}

/// **One price that is wrong takes the venue out, and its pool for good**:
/// the rest is shown again from nothing, on [`AGAIN`] times the fills, and
/// on as many times those after a second pool's; it is never closed.
#[test]
fn a_wrong_price_takes_all_out_and_its_pool_for_good() {
    let wrong = || Price::Wrong("quoted 5 and filled 4".into());
    let mut c = case();
    all_run(&mut c, 1);
    all_run(&mut c, 7);
    priced(&mut c, 20, 3);
    assert!(c.proved());
    assert!(c.told(None, key(7), wrong()) && !c.told(None, key(7), wrong()));
    assert!(!c.proved() && c.shown.is_empty());
    assert_eq!(c.refused().as_deref(), Some("quoted 5 and filled 4"));

    priced(&mut c, 198, 3);
    all_run(&mut c, 1);
    all_run(&mut c, 7);
    assert!(c.refused().is_some(), "ten times the fills are asked for");
    priced(&mut c, 2, 2);
    assert!(c.proved() && c.refused().is_none());
    for buy in [true, false] {
        c.told(Some(trade(7, 9, buy)), key(7), Price::Held);
    }
    assert_eq!(c.shown, BTreeSet::from([key(1)]), "the pool stays out");

    for pool in [8, 9] {
        c.told(None, key(pool), wrong());
    }
    for _ in 0..19 {
        priced(&mut c, 100, 3);
    }
    all_run(&mut c, 1);
    assert!(c.refused().is_some() && !c.proved());
    priced(&mut c, 100, 3);
    assert!(c.proved(), "two thousand after the second");
}

/// **A restart serves what was shown and forgets no wrong price**: the
/// swaps of a few pools do not refuse builds whose pools are in.
#[test]
fn a_restart_keeps_what_was_shown_and_what_was_wrong() {
    let runs = vec![(key(200), [1; 32], 100), (key(199), [2; 32], 90)];
    let of = |shown: &[u8], wrong: &[u8]| OfBuilds {
        shown: shown.iter().map(|n| key(*n)).collect(),
        wrong: wrong.iter().map(|n| key(*n)).collect(),
    };
    let mut c = Case::new(0, runs.clone(), Some(&of(&[20, 21], &[])));
    assert!(c.proved() && c.slot == 100);
    for pool in 1..5 {
        c.tried(&trade(pool, pool, true), 2, Did::Failed("0x4".into()));
    }
    assert!(c.proved(), "{:?}", c.refused());

    let mut c = Case::new(0, runs, Some(&of(&[], &[7])));
    all_run(&mut c, 1);
    priced(&mut c, 100, 3);
    assert!(!c.proved() && c.refused().is_some_and(|why| why.contains("priced wrong")));
}

/// **A wallet trades with its own accounts alone**: one it gave away, or
/// frozen, on either side, says nothing of the build.
#[test]
fn a_wallet_whose_account_is_anothers_is_not_tried() {
    let coins = |of: u8, state: u8| {
        let mut data = vec![0u8; 165];
        data[32..64].copy_from_slice(key(of).as_ref());
        data[64..72].copy_from_slice(&1_000u64.to_le_bytes());
        data[108] = state;
        dad_venue::Account {
            owner: TOKEN_PROGRAM,
            lamports: 2_039_280,
            data: data.into(),
        }
    };
    let swap = Swap {
        place: 0,
        pool: key(1),
        wallet: key(60),
        input: key(201),
        output: key(202),
        amount: 10,
        mode: Mode::ExactIn,
    };
    let holds = |from, to| {
        let mut read = wallet::Read::default();
        let payer = dad_venue::Account {
            owner: SYSTEM_PROGRAM,
            lamports: 1_000_000_000,
            data: Vec::new().into(),
        };
        read.0.insert(key(60), Some(payer));
        read.0.insert(key(61), from);
        read.0.insert(key(62), to);
        super::holds(&read, &swap, [&key(61), &key(62)], 1_000)
    };
    assert!(holds(Some(coins(60, 1)), None) && holds(Some(coins(60, 1)), Some(coins(60, 1))));
    assert!(!holds(None, None), "none to give");
    for not_its in [coins(99, 1), coins(60, 2)] {
        assert!(!holds(Some(not_its.clone()), None));
        assert!(!holds(Some(coins(60, 1)), Some(not_its)));
    }
}

/// **A pool our swaps fail on stays out, and only it**: the build is
/// refused where one kind of swap runs on no pool and fails on as many as
/// are asked for, of two wallets.
#[test]
fn a_failing_swap_keeps_its_pool_out_and_refuses_what_never_runs() {
    let failed = || Did::Failed("custom program error: 0x1770".into());
    let mut c = case();
    all_run(&mut c, 1);
    priced(&mut c, 20, 3);
    for pool in 2..6 {
        c.tried(&trade(pool, pool, true), 2, failed());
    }
    assert!(
        c.proved() && c.shown.len() == 1,
        "sells run on another pool"
    );
    // The pool is left alone a while, then tried again.
    let t = trade(2, 2, true);
    c.told(Some(t), t.pool, Price::Held);
    let now = Instant::now();
    assert!(c.next(now).is_none_or(|t| t.pool != key(2)));
    let later = now + POOL_AGAIN + Duration::from_secs(1);
    assert!(std::iter::from_fn(|| c.next(later)).any(|t| t.pool == key(2)));
    all_run(&mut c, 2);
    assert!(c.shown.contains(&key(2)), "it runs now");

    let mut c = case();
    for pool in 1..4 {
        assert_eq!(c.refused(), None, "{pool}");
        c.tried(&trade(pool, 9, true), 2, failed());
    }
    assert_eq!(c.refused(), None, "one wallet's own trouble");
    c.tried(&trade(3, 10, true), 2, failed());
    // What another kind of swap does on the pool does not hide it.
    c.tried(&trade(3, 10, false), 0, failed());
    let why = c.refused().expect("refused");
    assert!(
        why.starts_with("our sell on ") && why.contains("0x1770"),
        "{why}"
    );
    c.tried(&trade(1, 9, true), 2, Did::Ran);
    assert_eq!(c.refused(), None, "it runs on one");
}

/// A kind of swap the pool says it quotes none of is excused; one that
/// shows nothing is not.
#[test]
fn only_a_swap_the_pool_does_not_offer_is_excused() {
    for (did, enters) in [(Did::Excused, true), (Did::Unfit, false)] {
        let mut c = case();
        for buy in [true, false] {
            c.told(Some(trade(1, 9, buy)), key(1), Price::Held);
        }
        for form in [0, 1, 2] {
            c.tried(&trade(1, 9, true), form, Did::Ran);
        }
        for _ in 0..5 {
            c.tried(&trade(1, 9, true), 3, did.clone());
        }
        assert_eq!(c.shown.contains(&key(1)), enters, "{did:?}");
    }
}

/// The trades kept are the newest, one for each pool and side.
#[test]
fn the_trades_kept_are_the_newest_of_each_pool_and_side() {
    let mut c = case();
    for wallet in 1..5 {
        for (pool, buy) in [(1, true), (1, false), (2, true)] {
            c.told(Some(trade(pool, wallet, buy)), key(pool), Price::Unjudged);
        }
    }
    let now = Instant::now();
    let kept: Vec<Trade> = std::iter::from_fn(|| c.next(now)).collect();
    let expected = [trade(2, 4, true), trade(1, 4, false), trade(1, 4, true)];
    assert_eq!(kept, expected);
}

fn ran(err: Option<&str>, logs: &[&str]) -> Simulated {
    Simulated {
        slot: 1,
        err: err.map(str::to_string),
        logs: logs.iter().map(|l| l.to_string()).collect(),
        units: Some(1),
    }
}

/// **What a failure is of**: the wallet's funds say nothing of the build,
/// the innermost program's error does.
#[test]
fn a_failure_of_the_wallets_funds_is_not_the_swaps() {
    assert_eq!(failed(&ran(None, &[])), None);
    let short = format!("Program {TOKEN_PROGRAM} failed: custom program error: 0x1");
    let venue = format!("Program {} failed: custom program error: 0x1770", key(200));
    let outer = format!("Program {} failed: custom program error: 0x1", key(3));
    let err = Some(r#"{"InstructionError":[3,{"Custom":1}]}"#);
    assert_eq!(failed(&ran(err, &[&short, &outer])), Some(Failed::Wallet));
    let of_swap = failed(&ran(err, &[&venue, &outer]));
    assert_eq!(of_swap, Some(Failed::Swap(venue.clone())));
    let blockhash = ran(Some("\"BlockhashNotFound\""), &[]);
    assert_eq!(failed(&blockhash), Some(Failed::Wallet));
    let other = ran(Some("\"ProgramAccountNotFound\""), &[]);
    assert!(matches!(failed(&other), Some(Failed::Swap(_))));
}

/// A swap that runs too near its compute limit does not show a pool.
#[test]
fn a_swap_leaves_a_tenth_of_its_compute() {
    assert!(spares(90_000, 100_000) && !spares(90_001, 100_000));
}

/// **What is served is what is in**: any pool of a venue not on its own
/// proof, and the pools in of one that is.
#[test]
fn a_venue_on_its_own_proof_serves_the_pools_in_alone() {
    let pools = BTreeSet::from([key(1), key(2)]);
    let served = [(4, &pools)];
    assert!(Own::of(&[]).is_none() && Own::is_of(None, &[]));
    let own = Own::of(&served).expect("a venue served");
    assert_eq!(own.venues, VenueSet::NONE.with(VenueIx(4)));
    assert!(own.serves(VenueIx(4), &key(2)) && !own.serves(VenueIx(4), &key(3)));
    assert!(own.serves(VenueIx(5), &key(3)));
    assert!(Own::is_of(Some(&own), &served) && !Own::is_of(None, &served));
    let other = BTreeSet::from([key(1), key(3)]);
    assert!(!Own::is_of(Some(&own), &[(4, &other)]));
    assert!(!Own::is_of(Some(&own), &[(5, &pools)]));
}

/// **The file is read as it is written**, and a line that does not read
/// costs its pool alone.
#[test]
fn the_file_holds_what_was_proved() {
    let dir = std::env::temp_dir().join(format!("own-proof-{}", std::process::id()));
    let path = dir.join(FILE);
    let ids = [(7u16, "One"), (9, "Two")];
    let line = |id: u16, build: u8, pool: u8| format!("{id} {} {}\n", hex(&[build; 32]), key(pool));
    let text = [
        "# One\n".to_string(),
        line(7, 1, 1),
        line(7, 1, 2),
        "7 zz nothing\n".to_string(),
        line(8, 1, 3),
        line(9, 2, 4).replace('\n', " more\n"),
        line(9, 2, 5),
        line(9, 2, 6).replace('\n', " wrong\n"),
        format!("9 {}+{} {}\n", hex(&[2; 32]), hex(&[3; 32]), key(7)),
    ]
    .concat();
    save(&path, &text).expect("written");
    let kept = load(&path, &ids);
    let of = |shown: &[u8], wrong: &[u8]| OfBuilds {
        shown: shown.iter().map(|n| key(*n)).collect(),
        wrong: wrong.iter().map(|n| key(*n)).collect(),
    };
    let expected = Kept::from([
        ((0, vec![[1; 32]]), of(&[1, 2], &[])),
        ((1, vec![[2; 32]]), of(&[5], &[6])),
        ((1, vec![[2; 32], [3; 32]]), of(&[7], &[])),
    ]);
    assert_eq!(kept, expected);
    std::fs::remove_dir_all(&dir).expect("removed");
    assert!(load(&path, &ids).is_empty());
}
