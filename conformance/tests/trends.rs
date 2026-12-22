//! **The Trends module against its program.**
//!
//! Every recorded curve (a deep one of each opening, one that has sold
//! nothing, and one that moved to its pool) is opened by the module from the
//! bench's accounts. The module quotes, builds, and the program runs what it
//! built with a slippage of zero: a quote one atom above what the program
//! pays reverts, one atom below fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_the_venues, names, one_atom_short, quote, recorded, request, swap, swap_alone,
    trades_by_its_bytes, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, LegReq, Mode, Pool, Query, Refusal, Role, Venue, Walk};
use dad_venue_trends::price::Trade;
use dad_venue_trends::program::PROGRAM;
use dad_venue_trends::{TrendsPool, MODULE};

const CASES: &str = "trends-";

/// The program's own error for a trade paid under its minimum
/// (`InsufficientOutputAmount`).
const UNDER_THE_MINIMUM: u32 = 6_002;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a curve is asked for, each way: from an atom to more than
/// any curve takes.
const LADDER: [u64; 9] = [
    1,
    1_000,
    1_000_003,
    100_000_000,
    10_000_000_000,
    80_000_000_000,
    10_000_000_000_000,
    1_000_000_000_000_000,
    100_000_000_000_000_000,
];

/// The curve of a case: the one account of it that is one.
fn pool_of(case: &Case) -> Address {
    let info = MODULE.info();
    let mut pools = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| *key);
    let pool = pools.next().expect("a case with no curve");
    assert_eq!(pools.next(), None, "a case with two curves");
    pool
}

fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The cases of a curve that trades.
fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(_, case, _)| {
            MODULE.trading(Role::Pool, &case.accounts[&pool_of(case)].data) == Some(true)
        })
        .collect()
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{name}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
                let leg = pool
                    .leg(&req, &bench.chain(), &bench.clock())
                    .unwrap_or_else(|decline| panic!("{name}: {decline}"));
                let keys = names(&leg);
                named += keys.len();
                assert_eq!(
                    unaccounted(&case, &bench, keys),
                    [],
                    "{name}: wallet {who}: named"
                );
            }
        }
    }
    assert_eq!((read, named), (0, 1_056), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every curve: the recipient receives the quote, the
/// trader gives the amount, and the same swap asked for one atom more is
/// refused by the program for its limit. Where the module has no number,
/// the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut most_buy, mut most_sale) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        one_atom_short(&bench, &*pool, &req, UNDER_THE_MINIMUM)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(
                            ran.outcome.token_delta(&ran.leg.destination),
                            i128::from(quoted.amount),
                            "{what}: paid"
                        );
                        assert_eq!(
                            -ran.outcome.token_delta(&ran.leg.source),
                            i128::from(amount),
                            "{what}: taken"
                        );
                        let units = ran.leg_units();
                        if buy {
                            most_buy = most_buy.max(units);
                        } else {
                            most_sale = most_sale.max(units);
                        }
                        println!("{what}: {} out, burnt {units}", quoted.amount);
                        // The row `venues/trends/tests/data/swaps.in` keeps.
                        println!(
                            "ROW {name} {} {amount} {} {}",
                            if buy { "buy" } else { "sell" },
                            quoted.amount,
                            quoted.fee_amount
                        );
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        // A buy past what fills the curve, which the program
                        // takes in part: held apart below.
                        if traded(&fresh, &case, &input, amount).is_some() {
                            continue;
                        }
                        // No number: the program refuses the swap of the
                        // amount for an atom.
                        let mut bench = fresh.clone();
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let Ok(sent) = swap(&mut bench, &*pool, &req) else {
                            panic!("{what}: no leg");
                        };
                        assert!(sent.outcome.is_err(), "{what}: the program ran it");
                        refused += 1;
                    }
                    Err(refusal) => panic!("{what}: {refusal}"),
                }
            }
        }
    }
    println!("the most a buy burnt {most_buy}, a sale {most_sale}");
    assert_eq!((ran_all, refused), (28, 17), "swaps run, refused by both");
}

/// The two trades the proofs below run on each curve.
const TRADES: [(bool, u64, u64); 2] = [
    (true, 1_000_000_000, 2_345_678_901),
    (false, 10_000_000_000_000, 12_345_678_901_234),
];

/// **Another wallet is paid**, each way, into its token account; and
/// **another wallet pays**: the fee and the token accounts are the payer's,
/// the amounts the trader's, sent beside the creation of the token accounts
/// and alone.
#[test]
fn another_wallet_is_paid_and_another_wallet_pays() {
    let (mut paid, mut paying) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, amount, _) in TRADES {
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            let what = format!("{name}: {amount} of {input}");
            // A curve with nothing to pay a sale.
            let Ok(q) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) else {
                continue;
            };
            let mut bench = fresh.clone();
            let req = LegReq {
                recipient: ANOTHER,
                ..request(&bench, &*pool, &input, amount, q.amount, Mode::ExactIn)
            };
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, q.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(q.amount),
                "{what}: the other wallet"
            );
            paid += 1;
            for alone in [false, true] {
                let mut bench = fresh.clone();
                bench.payer = ANOTHER;
                let req = request(&bench, &*pool, &input, amount, q.amount, Mode::ExactIn);
                let sent = if alone {
                    swap_alone(&mut bench, &*pool, &req)
                } else {
                    swap(&mut bench, &*pool, &req)
                };
                let ran = sent
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, q.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                paying += 1;
            }
        }
    }
    assert_eq!((paid, paying), (5, 10));
}

/// **The leg's input is where it says**: another amount written at
/// `amount_in_at` is the amount traded, and the quote of that amount is
/// what the program pays; a minimum of zero is the request's, which the
/// program takes.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut moved = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, amount, other) in TRADES {
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            let Ok(then) = quote(&fresh, &*pool, &input, other, Mode::ExactIn, Walk::WIDEST) else {
                continue;
            };
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, 0, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, other)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            let req = LegReq {
                amount_in: other,
                ..req
            };
            holds(&bench, &case, &*pool, &req, &ran, (other, then.amount))
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            moved += 1;
        }
    }
    assert_eq!(moved, 5);
}

/// **A trade burns no more than its leg declares, whoever trades**, and
/// what is declared over it is bounded.
#[test]
fn a_trade_burns_what_its_leg_declares_for_every_wallet() {
    let (mut ran_all, mut least, mut most) = (0, u64::MAX, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, amount, _) in TRADES {
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            for who in 0..WALLETS {
                let mut bench = fresh.as_wallet(who);
                let Ok(q) = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let req = request(&bench, &*pool, &input, amount, q.amount, Mode::ExactIn);
                let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
                let (declared, burnt) = (u64::from(ran.leg.compute_units), ran.leg_units());
                let spare = declared.checked_sub(burnt).unwrap_or_else(|| {
                    panic!("{name}: wallet {who}: {burnt} of {declared}");
                });
                (least, most) = (least.min(spare), most.max(spare));
                ran_all += 1;
            }
        }
    }
    println!("spare: {least} to {most}");
    assert!(most <= 6_000, "{most} units declared and not burnt");
    assert_eq!(ran_all, 40);
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// and `dad-tx` declare them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in recorded(CASES) {
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
            if info.proved.iter().any(|b| b.program == *program) {
                cases_ran.insert((*program, build.sha256, build.deployed_slot));
                assert!(
                    info.proved.iter().any(|b| b.program == *program
                        && b.sha256 == build.sha256
                        && b.deployed_slot == build.deployed_slot),
                    "{name}: {program} deployed at {} with SHA-256 {} is not in the module's \
                     `proved`",
                    build.deployed_slot,
                    build.sha256_hex()
                );
            }
        }
        assert!(case.programs.contains_key(&PROGRAM), "{name}");
        let declared = std::iter::once((info.program, info.image))
            .chain(info.also_loads.iter().copied())
            .chain(dad_tx::budget::IMAGES);
        for (program, image) in declared {
            let Some(recorded) = case.programs.get(&program) else {
                continue;
            };
            assert_eq!(image, recorded.image(), "{name}: the image of {program}");
            images += 1;
        }
    }
    assert_eq!(images, 16, "images held to the chain's");
    assert_eq!((info.proved.len(), cases_ran.len()), (1, 1));
}

/// **What each recorded curve says before it is opened** holds against the
/// pool opened from it, and what it works out against its quotes, on every
/// case; and its account is told for what it is by this module.
#[test]
fn the_bytes_and_what_is_worked_out_hold_on_every_case() {
    let mut held = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let chain = fresh.chain();
        let clock = fresh.clock();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        held += 1;
    }
    assert_eq!(held, 4, "cases held");
}

/// What the program takes and pays for `amount` of `input`, as the module
/// prices it, or nothing.
fn traded(bench: &Bench, case: &Case, input: &Address, amount: u64) -> Option<Trade> {
    let pool = TrendsPool::at(pool_of(case), &bench.chain()).unwrap();
    pool.traded(&Query {
        accounts: &bench.chain(),
        clock: &bench.clock(),
        input: *input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
    .ok()
}

/// **A buy past what fills the curve takes what fills it and pays what
/// [`TrendsPool::traded`] says**, its quote refused, its leg naming no place
/// for its input; the curve it leaves is complete, and refuses every trade,
/// the module's and the program's.
#[test]
fn a_buy_that_fills_the_curve_is_taken_in_part_and_completes_it() {
    let (mut filled, mut refused) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let input = pair.quote.mint;
        for amount in [90_000_000_000, 500_000_000_000] {
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
            assert_eq!(quoted, Err(Refusal::NoDepth), "{name}");
            let t = traded(&fresh, &case, &input, amount).expect("a trade");
            assert!(t.takes < amount, "{name}");
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, t.amount, Mode::ExactIn);
            one_atom_short(&bench, &*pool, &req, UNDER_THE_MINIMUM)
                .unwrap_or_else(|why| panic!("{name}: an atom short: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (t.takes, t.amount))
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            assert_eq!(ran.leg.amount_in_at, None, "{name}");
            assert_eq!(
                -ran.outcome.token_delta(&ran.leg.source),
                i128::from(t.takes),
                "{name}"
            );
            filled += 1;
            // The curve is complete: a leg built before is refused.
            let after = open(&bench, &case);
            for input in [pair.quote.mint, pair.base.mint] {
                let q = quote(
                    &bench,
                    &*after,
                    &input,
                    1_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST,
                );
                assert!(matches!(q, Err(Refusal::Inactive(_))), "{name}");
                let req = request(&fresh, &*pool, &input, 1_000_000, 0, Mode::ExactIn);
                let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                let mut bench = bench.clone();
                bench.create_token_accounts(&leg).unwrap();
                let side = pair.side(&input).unwrap();
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, 1_000_000)
                    .unwrap();
                let why = bench.run(&leg).unwrap_err();
                assert!(is_the_venues(&why, &PROGRAM, COMPLETED), "{name}: {why}");
                refused += 1;
            }
        }
    }
    assert_eq!((filled, refused), (6, 12));
}

/// The program's error for a trade of a complete curve (`PoolCompleted`).
const COMPLETED: u32 = 6_007;

/// **A curve that moved to its pool answers nothing.**
#[test]
fn a_curve_that_moved_is_inactive() {
    let mut stopped = 0;
    for (name, case, fresh) in recorded("trends-migrated") {
        let pool = open(&fresh, &case);
        trades_by_its_bytes(&MODULE, &fresh, &*pool, false, &name).unwrap();
        for input in [pool.pair().quote.mint, pool.pair().base.mint] {
            let q = quote(
                &fresh,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert!(matches!(q, Err(Refusal::Inactive(_))), "{name}");
            let req = request(&fresh, &*pool, &input, 1_000_000, 0, Mode::ExactIn);
            assert!(pool.leg(&req, &fresh.chain(), &fresh.clock()).is_err());
        }
        stopped += 1;
    }
    assert_eq!(stopped, 1);
}
