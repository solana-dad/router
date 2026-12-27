//! **What a swap sent alone promises, the venue's program holds.** A step
//! sent as its venue's own instruction has nothing around it that holds the
//! trader's minimum, or an exact-out's maximum: the answer states it, and
//! the instruction has to keep it. A pool whose instruction cannot says so
//! ([`Pool::requires_swap_program`](dad_venue::Pool)), and is never sent
//! alone.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dad_conformance::proof::{each_recorded, quote, request, short_by_an_atom};
use dad_conformance::prove::pools;
use dad_conformance::route::public;
use dad_conformance::{Bench, Outcome};
use dad_venue::{Address, Leg, LegReq, Mode, Pool, Role, Walk};

/// The venues whose instruction carries no minimum and needs none: each
/// pays at a rate no instruction of its program moves, or fails, and its
/// leg is declined for an atom more. A venue comes in here once that has
/// been read in its program.
const FIXED_RATE: [&str; 3] = ["SaberDecimals", "SanctumSols", "Solayer"];

/// The sizes a pool is asked, an exact input or an exact output.
const SIZES: [u64; 4] = [10_007, 1_000_003, 250_000_001, 40_000_000_003];

/// **One atom past what a swap does, and it does not run**: every recorded
/// pool of every module, both ways, exact in and pinned exact out. The
/// same swap runs as quoted first, with the same tokens in the wallet.
#[test]
fn a_swap_sent_alone_holds_its_limit() {
    let mut held: BTreeMap<&str, u32> = BTreeMap::new();
    let mut declined: BTreeSet<&str> = BTreeSet::new();
    let mut program: BTreeSet<&str> = BTreeSet::new();
    let mut loose = Vec::new();
    for (name, case, fresh) in each_recorded("") {
        for venue in public() {
            let info = venue.info();
            if !(case.accounts.values()).any(|a| info.role(&a.owner, &a.data) == Some(Role::Pool)) {
                continue;
            }
            // Recorded for another venue's swap, and not whole for its own.
            let Ok(pools) = pools(venue, &case, &fresh) else {
                continue;
            };
            for pool in pools {
                let pair = pool.pair();
                for input in [pair.base.mint, pair.quote.mint] {
                    let pinned = info.pins(&pair, &input) && pool.quotes_exact_out(&input);
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        if mode == Mode::ExactOut && !pinned {
                            continue;
                        }
                        if pool.requires_swap_program(&input, mode) {
                            program.insert(info.name);
                            continue;
                        }
                        // The largest that runs says it, and the smallest.
                        let mut asked = 0;
                        for amount in SIZES {
                            if asked == 2 {
                                break;
                            }
                            let Ok(quoted) =
                                quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST)
                            else {
                                continue;
                            };
                            let (amount_in, amount_out) = match mode {
                                Mode::ExactIn => (amount, quoted.amount),
                                Mode::ExactOut => (quoted.amount, amount),
                            };
                            let req = LegReq {
                                walk_steps: quoted.walk_steps,
                                ..request(&fresh, &*pool, &input, amount_in, amount_out, mode)
                            };
                            let mut bench = fresh.clone();
                            let side = pair.side(&input).expect("a mint of the pool");
                            if !side.native {
                                let trader = bench.trader;
                                if bench
                                    .fund(&trader, &side.mint, &side.token_program, req.max_in())
                                    .is_err()
                                {
                                    continue;
                                }
                            }
                            let run = |req: &LegReq| {
                                let mut bench = bench.clone();
                                pool.leg(req, &bench.chain(), &bench.clock())
                                    .map(|leg| bench.run(&leg).is_ok())
                            };
                            if run(&req) != Ok(true) {
                                continue;
                            }
                            asked += 1;
                            match run(&short_by_an_atom(&req)) {
                                Ok(false) => *held.entry(info.name).or_default() += 1,
                                Ok(true) => loose.push(format!(
                                    "{}: {name}: {amount} of {input}, {mode:?}: ran an atom \
                                     past its limit",
                                    info.name
                                )),
                                Err(_) => {
                                    declined.insert(info.name);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    println!("held {held:?}\ndeclined {declined:?}\nthe swap program's {program:?}");
    assert!(loose.is_empty(), "{}", loose.join("\n"));
    let never: Vec<&str> = (declined.iter().copied())
        .filter(|name| !held.contains_key(name))
        .collect();
    assert_eq!(
        never, FIXED_RATE,
        "venues that hold no minimum of their own"
    );
}

/// **And wherever others moved the pool before it landed**: built on the
/// recorded state for the most the pool quotes, a half and a twentieth of
/// it, at 1% of slippage, each swap lands after another wallet took three,
/// six or nine tenths of that most the same way; and again on the pool with
/// a five-hundredth of that left. It pays its minimum, or its
/// output pinned whole, or fails. A program that fills what is left and
/// succeeds, its minimum scaled down or none asked, is what this finds:
/// nothing of it shows on a pool that stands still.
#[test]
fn a_swap_sent_alone_pays_its_minimum_after_others_took_most_of_the_pool() {
    let (mut paid, mut refused) = (BTreeMap::new(), BTreeMap::new());
    let mut loose = Vec::new();
    for (name, case, fresh) in each_recorded("") {
        for venue in public() {
            let info = venue.info();
            if !(case.accounts.values()).any(|a| info.role(&a.owner, &a.data) == Some(Role::Pool)) {
                continue;
            }
            let Ok(opened) = pools(venue, &case, &fresh) else {
                continue;
            };
            for pool in &opened {
                let pair = pool.pair();
                for input in [pair.base.mint, pair.quote.mint] {
                    let pinned = info.pins(&pair, &input) && pool.quotes_exact_out(&input);
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        if (mode == Mode::ExactOut && !pinned)
                            || pool.requires_swap_program(&input, mode)
                        {
                            continue;
                        }
                        let what = format!("{}: {name}: {input}, {mode:?}", info.name);
                        let open = |bench: &Bench| pools(venue, &case, bench).unwrap_or_default();
                        let mut all = after_others(&fresh, &**pool, &input, mode);
                        if let Some((bench, pool)) =
                            nearly_taken(&fresh, &**pool, &input, mode, &open)
                        {
                            all.extend(after_others(&bench, &*pool, &input, mode));
                        }
                        for landed in all {
                            match landed {
                                None => *refused.entry(info.name).or_insert(0) += 1,
                                Some((got, least)) if got >= least => {
                                    *paid.entry(info.name).or_insert(0) += 1;
                                }
                                Some((got, least)) => {
                                    loose.push(format!("{what}: paid {got}, held to {least}"));
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    println!("paid {paid:?}\nrefused {refused:?}");
    assert!(loose.is_empty(), "{}", loose.join("\n"));
    assert!(paid.len() > 30, "swaps that landed say something: {paid:?}");
}

/// The most `pool` quotes of `input`, near enough.
fn most(bench: &Bench, pool: &dyn Pool, input: &Address, mode: Mode) -> Option<u64> {
    let quotes = |amount: &u64| quote(bench, pool, input, *amount, mode, Walk::WIDEST).is_ok();
    let mut most = (8..58).rev().map(|n| 1u64 << n).find(quotes)?;
    let mut past = most * 2;
    for _ in 0..14 {
        let middle = most + (past - most) / 2;
        match quotes(&middle) {
            true => most = middle,
            false => past = middle,
        }
    }
    Some(most)
}

/// A swap of `amount` as `bench`'s trader builds it, at 1% of slippage.
fn asked(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Option<(LegReq, Leg)> {
    let quoted = quote(bench, pool, input, amount, mode, Walk::WIDEST).ok()?;
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let req = LegReq {
        walk_steps: quoted.walk_steps,
        slippage_bps: 100,
        ..request(bench, pool, input, amount_in, amount_out, mode)
    };
    let leg = pool.leg(&req, &bench.chain(), &bench.clock()).ok()?;
    Some((req, leg))
}

/// `leg` run with what it takes in the trader's wallet.
fn run(bench: &mut Bench, pool: &dyn Pool, (req, leg): &(LegReq, Leg)) -> Option<Outcome> {
    let side = pool.pair().side(&req.input)?;
    if !side.native {
        let trader = bench.trader;
        (bench.fund(&trader, &side.mint, &side.token_program, req.max_in())).ok()?;
    }
    bench.run(leg).ok()
}

/// The pool once a wallet took all but a five-hundredth of the most it
/// quotes: what is left then costs one price, near enough, and only its end
/// can stop a swap within its slippage.
fn nearly_taken(
    fresh: &Bench,
    pool: &dyn Pool,
    input: &Address,
    mode: Mode,
    open: &dyn Fn(&Bench) -> Vec<Arc<dyn Pool>>,
) -> Option<(Bench, Arc<dyn Pool>)> {
    let most = most(fresh, pool, input, mode)?;
    let mut bench = fresh.as_wallet(2);
    let first = asked(&bench, pool, input, most - most / 500, mode)?;
    run(&mut bench, pool, &first)?;
    let same = |other: &Arc<dyn Pool>| other.key() == pool.key() && other.pair() == pool.pair();
    let pool = open(&bench).into_iter().find(same)?;
    Some((bench.as_wallet(0), pool))
}

/// Each swap of `input` landed after another wallet's: refused, or what it
/// paid and the least it promised.
fn after_others(
    fresh: &Bench,
    pool: &dyn Pool,
    input: &Address,
    mode: Mode,
) -> Vec<Option<(i128, i128)>> {
    let mut landed = Vec::new();
    let Some(most) = most(fresh, pool, input, mode) else {
        return landed;
    };
    for amount in [most, most / 2, most / 20] {
        let Some(swap) = asked(fresh, pool, input, amount, mode) else {
            continue;
        };
        for tenths in [3, 6, 9] {
            let mut bench = fresh.as_wallet(1);
            let others = asked(&bench, pool, input, most / 10 * tenths, mode);
            if others
                .and_then(|others| run(&mut bench, pool, &others))
                .is_none()
            {
                continue;
            }
            let mut bench = bench.as_wallet(0);
            let (req, leg) = &swap;
            landed.push(run(&mut bench, pool, &swap).map(|ran| {
                let native = pool
                    .pair()
                    .side(&req.output)
                    .is_some_and(|side| side.native);
                let got = match native {
                    // Less what the trader paid beside the swap.
                    true => {
                        ran.lamport_delta(&bench.trader)
                            + i128::from(ran.fee)
                            + i128::from(leg.payer_rent)
                    }
                    false => ran.token_delta(&leg.destination),
                };
                let least = match mode {
                    Mode::ExactIn => req.min_out(),
                    Mode::ExactOut => req.amount_out,
                };
                (got, i128::from(least))
            }));
        }
    }
    landed
}
