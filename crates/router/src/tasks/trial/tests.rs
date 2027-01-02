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
    after(Before::default())
}

/// A case of a venue priced so on the build before.
fn after(was: Before) -> Case {
    let kept = OfBuilds {
        was,
        ..OfBuilds::default()
    };
    Case::new(0, vec![(key(200), [1; 32], 100)], &kept)
}

/// A quote of `quoted` for a million paid.
fn read(quoted: u64) -> Price {
    Price::Read(Read {
        quoted,
        real: 1_000_000,
        passed: false,
        slot: 101,
        signature: Sig::Prefix([7; 8]),
    })
}

/// The quote is the fill, but for its rounding.
fn held() -> Price {
    read(1_000_004)
}

/// A venue of `fills` fills a side, off by the `gaps` in turn.
fn known(fills: usize, gaps: &[i64]) -> Before {
    let mut was = Before::default();
    for i in 0..fills {
        for side in 0..2 {
            was.seen(Some(side), true);
            was.fill(side, gaps[i % gaps.len()]);
        }
    }
    was
}

/// `n` trades judged exact, on the pools from 1 to `pools`, each side.
fn priced(case: &mut Case, n: u8, pools: u8) {
    for i in 0..n {
        let t = trade(1 + i % pools, 50 + i, i % 2 == 0);
        case.told(Some(t), t.pool, held());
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
    c.told(Some(trade(1, 9, true)), key(1), held());
    assert!(c.shown.is_empty(), "nor is a buy a sell");
    c.told(Some(trade(1, 9, false)), key(1), held());
    assert!(c.shown.contains(&key(1)));
    assert!(!c.proved(), "one price shows nothing of the build");

    for form in 0..3 {
        c.told(Some(trade(2, 9, true)), key(2), held());
        c.told(Some(trade(2, 9, false)), key(2), held());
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
        c.told(Some(hides(i % 2 == 0)), key(1), held());
        c.told(None, key(1), held());
    }
    assert!(!c.priced && c.shown.is_empty() && c.trades.is_empty());
    for buy in [true, false] {
        c.told(Some(trade(1, 9, buy)), key(1), held());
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
        c.told(Some(t), t.pool, held());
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
        c.told(Some(trade(7, 9, buy)), key(7), held());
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

/// Trades told to `c` until `n` are, of three pools, the quotes off by
/// what `gap` says of the trade's number and side. How often it was taken
/// out.
fn trades(c: &mut Case, n: usize, gap: impl Fn(usize, bool) -> i64) -> usize {
    let mut out = 0;
    for i in 0..n {
        let t = trade(1 + (i / 2 % 3) as u8, (i % 90) as u8, i % 2 == 0);
        let quoted = 1_000_000 + gap(i / 2, t.buy);
        out += usize::from(c.told(Some(t), t.pool, read(quoted.unsigned_abs())));
        all_run(c, 1);
    }
    out
}

/// **A gap the venue had not is a wrong price**, over what is paid or under
/// it, on either side, whatever the self-check's bar forgives (red: not
/// judged, and the venue back on the other fills): any, where it was exact
/// or nothing is known of it; one of a size it never had, where it had
/// some. The pool is not lost for it.
#[test]
fn a_gap_the_venue_had_not_is_a_wrong_price() {
    let some = [0, 130, 160, -900];
    for (was, gap, buy) in [
        (Before::default(), 100, true),
        (known(2_000, &[0]), 500, false),
        (known(2_000, &[0, 30]), -100, true),
        (known(2_000, &some), 300, true),
        (known(2_000, &some), 1_200, false),
        (known(2_000, &some), -1_000, false),
    ] {
        let mut c = after(was);
        trades(&mut c, 200, |_, _| 0);
        assert!(c.proved());
        let off = (1_000_000 + gap) as u64;
        assert!(c.told(Some(trade(1, 9, buy)), key(1), read(off)), "{gap}");
        let why = c.refused().expect("refused");
        assert!(!c.proved() && why.contains("off by"), "{why}");
        trades(&mut c, if was.has_any() { 1_998 } else { 198 }, |_, _| 0);
        assert!(!c.proved(), "asked for more fills");
        trades(&mut c, 2, |_, _| 0);
        assert!(c.proved() && c.shown.contains(&key(1)), "{:?}", c.refused());
    }
}

/// **A gap as rare as it was takes no venue out**, once enough fills say
/// how rare it is; as often as one in a hundred it does.
#[test]
fn a_gap_as_rare_as_before_is_passed_over() {
    let mut c = after(known(8_000, &[0]));
    assert_eq!(trades(&mut c, 3_000, |_, _| 0), 0);
    let rare = |i: usize, buy: bool| if buy && i % 2_000 == 1_999 { 150 } else { 0 };
    assert_eq!(trades(&mut c, 40_000, rare), 0);
    assert!(c.proved());
    // Five basis points are passed over at no time.
    let large = |_: usize, buy: bool| if buy { 500 } else { 0 };
    assert_eq!(trades(&mut c, 2, large), 1);
    trades(&mut c, 4_000, |_, _| 0);
    assert!(c.proved());
    // Served for long, it goes at the first few off.
    let all = |_: usize, _: bool| 150;
    assert!(trades(&mut c, 8, all) > 0 && !c.proved());
}

/// **Off by less than a basis point on the whole** a venue does not come
/// back where it was not, on one side alone too, and it is said (red: the
/// fills to the atom counted, the others not); where it was, it does.
#[test]
fn a_little_off_on_the_whole_keeps_a_venue_out() {
    for of in [1usize, 3] {
        let off = |i: usize, buy: bool| if buy && i.is_multiple_of(of) { 90 } else { 0 };
        let mut c = after(known(2_000, &[0]));
        assert_eq!(trades(&mut c, 400, off), 0);
        let why = c.refused().expect("refused");
        assert!(
            !c.proved() && why.starts_with("its buys are quoted "),
            "{why}"
        );
        assert!(
            why.contains("over what they pay") && why.contains("were 0"),
            "{why}"
        );
        let mut before = Before::default();
        for i in 0..2_000 {
            before.fill(1, off(i, true));
            before.fill(0, 0);
        }
        let mut c = after(before);
        trades(&mut c, 400, off);
        assert!(c.proved(), "{:?}", c.refused());
    }
}

/// **A venue the module only nearly quotes is held to what it was**: back
/// where the new build is priced no worse, on ten times the fills; out
/// where its own gaps are more often, on trial or served.
#[test]
fn a_venue_with_a_gap_of_its_own_is_held_to_it() {
    let gaps = [0, 130, 160, 0, -900, 0, 0, 0];
    let was = known(4_000, &gaps);
    assert!(was.has_any() && !known(4_000, &[0, 40]).has_any());
    let as_it_was = |i: usize, _: bool| gaps[i % 8];
    let mut c = after(was);
    trades(&mut c, 198, as_it_was);
    assert!(
        !c.proved() && c.refused().is_none(),
        "two hundred are asked for"
    );
    trades(&mut c, 4_000, as_it_was);
    assert!(c.proved(), "{:?}", c.refused());
    let worse = |i: usize, _: bool| gaps[i % 8].max(130 * i64::from(i.is_multiple_of(2)));
    trades(&mut c, 8_000, worse);
    assert!(!c.proved(), "served, and worse");
    let why = c.refused().expect("refused");
    assert!(why.contains("over what they pay"), "{why}");
}

/// **Trades not read keep a build out from the first of them**: where they
/// were none, a build of which three in ten are not read never comes in
/// (red: their share asked for past a hundred trades, and the build in on
/// twenty fills); one of which they are as many as they were does.
#[test]
fn trades_not_read_keep_a_build_out_from_the_first() {
    for (before, back) in [(0, false), (3, true)] {
        let mut was = known(700, &[0]);
        for i in 0..200 * before {
            was.seen(Some(i % 2), false);
        }
        let mut c = after(was);
        for i in 0..300 {
            // Three of ten, of either side in turn.
            for n in 0..10 {
                let t = trade(1, 9, (i + n) % 2 == 0);
                let unread = [1, 4, 7].contains(&n);
                let price = if unread { Price::Unread } else { held() };
                c.told(Some(t), key(1), price);
            }
            all_run(&mut c, 1);
            assert!(back || !c.proved(), "in after {i} tens");
        }
        assert_eq!(c.proved(), back, "{:?}", c.refused());
        assert_eq!(c.refused().is_none(), back);
    }
}

/// **What the module prices none of hides nothing**: where it is more of
/// the trades than it was, of a side or of them all, the build stays out
/// and it is said, before enough fills are read. On a venue served it says
/// nothing of the build.
#[test]
fn trades_the_module_prices_none_of_keep_a_build_out() {
    let blind = |c: &mut Case, n: usize, sells: bool| {
        for i in 0..n {
            let t = trade(1, 9, !sells && i % 2 == 0);
            assert!(!c.told(Some(t), key(1), Price::Unread));
        }
    };
    for (was, sells) in [
        (known(200, &[0]), false),
        (known(200, &[0]), true),
        (Before::default(), false),
    ] {
        let mut c = after(was);
        blind(&mut c, 300, sells);
        assert!(c.refused().is_some(), "said before any is read");
        trades(&mut c, 100, |_, _| 0);
        let why = c.refused().expect("refused");
        assert!(!c.proved() && why.contains("no price is read of"), "{why}");
        trades(&mut c, 3_000, |_, _| 0);
        assert!(c.proved(), "read again, it comes back");
        blind(&mut c, 9_000, sells);
        assert!(c.proved(), "anybody's trades take none served out");
    }
}

/// **A restart serves what was shown and forgets no wrong price**: the
/// swaps of a few pools do not refuse builds whose pools are in.
#[test]
fn a_restart_keeps_what_was_shown_and_what_was_wrong() {
    let runs = vec![(key(200), [1; 32], 100), (key(199), [2; 32], 90)];
    let of = |shown: &[u8], wrong: &[u8]| OfBuilds {
        shown: shown.iter().map(|n| key(*n)).collect(),
        wrong: wrong.iter().map(|n| key(*n)).collect(),
        misses: 0,
        was: Before::default(),
    };
    let mut c = Case::new(0, runs.clone(), &of(&[20, 21], &[]));
    assert!(c.proved() && c.slot == 100);
    for pool in 1..5 {
        c.tried(&trade(pool, pool, true), 2, Did::Failed("0x4".into()));
    }
    assert!(c.proved(), "{:?}", c.refused());

    let mut c = Case::new(0, runs, &of(&[], &[7]));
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
        holds(&read, &swap, [&key(61), &key(62)], 1_000)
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
    c.told(Some(t), t.pool, held());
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
            c.told(Some(trade(1, 9, buy)), key(1), held());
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

/// **A venue still out says what is missing**: the fills read of those
/// asked for, then the swap of ours that fails, then the refusal.
#[test]
fn a_build_not_served_yet_says_what_is_missing() {
    let mut c = case();
    c.told(Some(trade(1, 9, true)), key(1), held());
    let said = c.lacks();
    assert!(
        said.contains("1 buys and 0 sells priced, of 20 asked for and 5 of each side"),
        "{said}"
    );
    priced(&mut c, 20, 3);
    assert!(!c.proved());
    c.tried(&trade(1, 9, true), 2, Did::Failed("0x1770".into()));
    let said = c.lacks();
    assert!(said.contains("its prices are shown"), "{said}");
    assert!(said.contains("0 pools in"), "{said}");
    assert!(said.contains("0x1770"), "{said}");
    c.told(None, key(1), Price::Wrong("panicked on it".into()));
    let said = c.lacks();
    assert!(said.contains("refused it: panicked on it"), "{said}");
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
    assert_eq!(of_swap, Some(Failed::Swap(venue)));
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
    let was = known(150, &[0, 250, -40]);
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
        format!("9 {} was {} 3\n", hex(&[2; 32]), was.text()),
        format!("9 {} was {}\n", hex(&[5; 32]), was.text()),
        format!("7 listed 2a {}\n", was.text()),
        // Of a module that named other builds.
        format!("9 listed 2b {}\n", was.text()),
        "9 listed 1,2\n".to_string(),
        format!("9 {} was 1,2\n", hex(&[4; 32])),
    ]
    .concat();
    save(&path, &text).expect("written");
    let named = [0x2a, 0x2c].map(|builds| Named {
        builds,
        revision: 0,
    });
    let (kept, listed) = load(&path, &ids, &named);
    assert_eq!(listed, [was, Before::default()]);
    let of = |shown: &[u8], wrong: &[u8]| OfBuilds {
        shown: shown.iter().map(|n| key(*n)).collect(),
        wrong: wrong.iter().map(|n| key(*n)).collect(),
        misses: 0,
        was: Before::default(),
    };
    let two = OfBuilds {
        was,
        misses: 3,
        ..of(&[5], &[6])
    };
    let expected = Kept::from([
        ((0, vec![[1; 32]]), of(&[1, 2], &[])),
        ((1, vec![[2; 32]]), two),
        ((1, vec![[2; 32], [3; 32]]), of(&[7], &[])),
    ]);
    assert_eq!(kept, expected);
    std::fs::remove_dir_all(&dir).expect("removed");
    assert!(load(&path, &ids, &named).0.is_empty());
}

/// **A module corrected on the same builds begins its history again**: how
/// its venue was priced, on the builds a list names and before those on
/// trial, is the module's before; the pools shown, those wrong and the
/// gaps counted stay. The same module reads back all of it, and one never
/// corrected writes the file as it always was.
///
/// Red (the history kept by the builds named alone): the corrected module
/// lets a new build in with the gap of the one before.
#[test]
fn a_module_corrected_on_the_same_builds_begins_its_history_again() {
    use dad_venue::{Accounts, Candidate, Info, Pool, Refusal, Row, Venue};

    /// The kit's vaults at a revision of their module.
    struct At(u32);
    impl Venue for At {
        fn info(&self) -> &'static Info {
            dad_testkit::KIT_VAULTS.info()
        }
        fn revision(&self) -> u32 {
            self.0
        }
        fn open(&self, at: &Candidate, held: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
            dad_testkit::KIT_VAULTS.open(at, held)
        }
        fn row(&self) -> Row {
            dad_testkit::KIT_VAULTS.row()
        }
    }
    static FIRST: At = At(0);
    static CORRECTED: At = At(1);

    let dir = std::env::temp_dir().join(format!("own-proof-module-{}", std::process::id()));
    let mut settings = Settings::default();
    settings.state.dir = Some(dir.clone());
    settings.verify.own_proof = true;
    settings.verify.on_unverified = OnUnverified::Stop;
    let of = |module: &'static At| {
        let registry = dad_venue::Registry::new([module as &'static dyn Venue]).unwrap();
        Trial::new(&settings, &registry)
    };
    // Every fill ten basis points over what is paid.
    let was = known(150, &[1_000]);
    let proved = |was: Before| {
        let of = OfBuilds {
            shown: BTreeSet::from([key(1)]),
            wrong: BTreeSet::from([key(2)]),
            misses: 3,
            was,
        };
        Kept::from([((0, vec![[1; 32]]), of)])
    };
    let wrong = |history: &Before| history.wrong(&known(1, &[1_000]), 0, 1_000);
    for (wrote, next) in [(&FIRST, &CORRECTED), (&CORRECTED, &FIRST)] {
        let trial = of(wrote);
        *lock(&trial.listed) = vec![was];
        *lock(&trial.proved) = proved(was);
        let text = trial.text();
        assert_eq!(text.contains(" 3\n"), wrote.0 == 0, "{text}");
        save(&dir.join(FILE), &text).expect("written");

        let same = of(wrote);
        assert_eq!(*lock(&same.listed), [was]);
        assert_eq!(*lock(&same.proved), proved(was));
        assert!(!wrong(&lock(&same.listed)[0]));

        let other = of(next);
        assert!(wrong(&lock(&other.listed)[0]), "the gap of the one before");
        assert_eq!(*lock(&other.listed), [Before::default()]);
        assert_eq!(*lock(&other.proved), proved(Before::default()));
    }
    std::fs::remove_dir_all(&dir).expect("removed");
}

/// **A pool behind the gate is not tried**: the chain moved it in a hole of
/// the feed the repair has not come to, and our swap, priced on the state
/// held, would fail for it. It says nothing of the build; once the pool is
/// read again, the swap is built on what it holds now and runs.
///
/// Red (built on the state held): the pool failed.
#[test]
fn a_pool_a_hole_may_have_moved_is_not_tried() {
    use crate::faults::node::hand;
    use crate::faults::*;
    use crate::tasks::cold::tests::block_on;
    use dad_source::{Event, Why};
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;

    let spec = VaultsSpec::canonical(coin(9), [2_000_000_000, 1_000_000_000]);
    let mut moved = spec;
    moved.reserves = [1_800_000_000, 1_111_111_112];
    // The accounts of the pool at `slot`, its own first, and their writer.
    let written = |spec: &VaultsSpec, slot| {
        let mut chain = Chain::new();
        spec.put(&mut chain);
        let mut accounts: Vec<_> = chain.iter().map(|(k, a)| (*k, a.clone())).collect();
        accounts.sort_by_key(|(k, _)| *k != spec.key);
        let keys: Vec<Address> = accounts.iter().map(|(k, _)| *k).collect();
        let mut out: Vec<Event> = accounts.iter().map(|(k, a)| write(*k, a, slot)).collect();
        out.push(transaction(slot, &keys));
        out
    };
    let swap = Swap {
        place: 1,
        pool: spec.key,
        wallet: key(0x71),
        input: WRAPPED_SOL_MINT,
        output: coin(9),
        amount: 1_000_000,
        mode: Mode::ExactIn,
    };
    let payer = dad_venue::Account {
        owner: SYSTEM_PROGRAM,
        lamports: 1_000_000_000_000,
        data: Vec::new().into(),
    };
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    let mut before = genesis();
    before.extend(written(&spec, FIRST));
    before.push(write(swap.wallet, &payer, FIRST));
    before.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(before);
    settles(&router, &hands.node, 30);
    let is = |status: Status| {
        let pools = router.index().census().pools;
        let of = pools.iter().find(|p| p.key == spec.key);
        of.is_some_and(|p| p.status == status)
    };
    let ran = |err: Option<&str>| Simulated {
        slot: FIRST + 30,
        err: err.map(str::to_string),
        logs: Vec::new(),
        units: Some(1),
    };
    let tries = || block_on(async { tried(&router.ctx, &swap, 1).await.expect("it answers") });
    // The start is a hole of its own: its repair done, the pool trades.
    let repaired = || !router.store().coverage().repairing();
    assert!(within(60, || repaired() && is(Status::Trades)));
    // A swap is built on the deploy and on the pool's two mints as well,
    // which the start reads apart from the repair.
    let read = |mint: &Address| {
        let index = router.index();
        let id = index.mint(mint);
        id.is_some_and(|id| index.mint_info(id).mint.is_ok())
    };
    let mints = || read(&swap.input) && read(&swap.output);
    assert!(within(60, || router.deploy().builds().is_ok() && mints()));
    hands.node.runs(ran(None));
    assert_eq!(tries(), Did::Ran);

    let keys = [spec.key, spec.state.base_vault, spec.state.quote_vault];
    hands.node.not_reached(&keys);
    hands.say(Event::Closed(Why::Ended));
    let mut lost = written(&moved, FIRST + 12);
    lost.extend(slots(FIRST + 11, FIRST + 20, |_| Vec::new()));
    lost.into_iter().for_each(|e| hands.lose(e));
    hands.say(opened(2, None));
    hands.all(slots(FIRST + 21, FIRST + 30, |_| Vec::new()));
    assert!(within(60, || is(Status::Gated)), "behind the gate");
    hands.node.runs(ran(Some("less than the least it takes")));
    assert_eq!(tries(), Did::Unfit);

    hands.node.not_reached(&[]);
    let again = within(60, || repaired() && is(Status::Trades));
    assert!(again, "read again");
    hands.node.runs(ran(None));
    assert_eq!(tries(), Did::Ran);
    router.stop();
}
