//! **PancakeSwap, proved on the recorded pools.**
//!
//! Each recorded pool is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison. Both directions, exact-in and
//! exact-out. A pool whose swaps are disabled is refused by both. The fee is
//! taken from the input, so an exact-out is priced both ways.

use std::sync::Arc;

use dad_conformance::bench::wallet;
use dad_conformance::proof::{
    holds, is_an_error_of, is_the_venues, names, one_atom_short, quote, recorded, request, swap,
    trades_by_its_bytes, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_tx::budget::COMPUTE_UNITS_MOST;
use dad_venue::{check, Address, Candidate, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_pancakeswap::accounts::PoolState;
use dad_venue_pancakeswap::{program, MODULE};

const CASES: &str = "pancakeswap-";

/// `TooLittleOutputReceived`.
const TOO_LITTLE_PAID: u32 = 6_022;
/// `TooMuchInputPaid`.
const TOO_MUCH_TAKEN: u32 = 6_023;
/// `NotApproved`: swaps disabled on the pool.
const NOT_APPROVED: u32 = 6_001;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(7);

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 6] = [
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
];

fn cases() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
}

fn pool_of(case: &Case) -> Address {
    let info = MODULE.info();
    let mut pools = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| *key);
    let pool = pools.next().expect("a case with no pool");
    assert_eq!(pools.next(), None, "a case with two pools");
    pool
}

fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The first amount of the ladder the pool prices for `input`, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER.iter().find_map(|amount| {
        quote(bench, pool, input, *amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (*amount, quoted.amount))
    })
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    use dad_conformance::bench::WALLETS;
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
                let leg = pool
                    .leg(&req, &bench.chain(), &bench.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                let keys = names(&leg);
                named += keys.len();
                assert_eq!(
                    unaccounted(&case, &bench, keys),
                    [],
                    "{what}: wallet {who}: named"
                );
            }
        }
    }
    assert_eq!((read, named), (93, 1560), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool. Where the module has no number, the program
/// refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut past_a_transaction) = (0, 0, 0);
    let mut short: Vec<String> = Vec::new();
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!(quoted.fee_mint, input, "{what}");
                        let mut bench = fresh.clone();
                        let mut req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        req.walk_steps = quoted.walk_steps;
                        // A walk of more turns than a transaction has units
                        // for is not sent.
                        let declared = pool
                            .leg(&req, &bench.chain(), &bench.clock())
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .compute_units;
                        if declared > COMPUTE_UNITS_MOST {
                            past_a_transaction += 1;
                            continue;
                        }
                        one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let received = ran.outcome.token_delta(&ran.leg.destination);
                        let paid = -ran.outcome.token_delta(&ran.leg.source);
                        assert_eq!(
                            (paid, received),
                            (i128::from(amount), i128::from(quoted.amount)),
                            "{what}: paid and received"
                        );
                        let units = ran.leg_units();
                        if u64::from(ran.leg.compute_units) * 5 < units * 6 {
                            short.push(format!(
                                "{what}: burnt {units} of the {} declared",
                                ran.leg.compute_units
                            ));
                        }
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) | Err(Refusal::Unsupported(_)) => {
                        let mut bench = fresh.clone();
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .outcome
                            .err()
                            .unwrap_or_else(|| {
                                panic!("{what}: the module refuses and the program ran")
                            });
                        assert!(
                            is_an_error_of(&why, &program::PROGRAM),
                            "{what}: not the program's own refusal: {why}"
                        );
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    assert_eq!(short, Vec::<String>::new(), "swaps with no fifth of margin");
    assert_eq!(
        (ran_all, refused, past_a_transaction),
        (33, 2, 1),
        "swaps to the atom, refused by both, past a transaction"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, and pays exactly the output. The fee is on the input, so both
/// directions are priced.
#[test]
fn an_exact_out_takes_what_the_module_quoted_to_the_atom() {
    let mut ran_all = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in [1_000_000u64, 10_000_000, 1_000_000_000] {
                let what = format!("{name}: the output of about {amount} of {input}");
                let Ok(reference) =
                    quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let want = reference.amount / 2;
                if want == 0 {
                    continue;
                }
                let quoted = match quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST)
                {
                    Ok(quoted) => quoted,
                    // The output's mint withholds a fee: the next proof.
                    Err(Refusal::Unsupported(_)) if !pool.quotes_exact_out(&input) => {
                        continue;
                    }
                    Err(why) => panic!("{what}: {why}"),
                };
                let mut bench = fresh.clone();
                let mut req = request(&bench, &*pool, &input, quoted.amount, want, Mode::ExactOut);
                req.walk_steps = quoted.walk_steps;
                one_atom_short(&bench, &*pool, &req, TOO_MUCH_TAKEN)
                    .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {want} for {}: {why}", quoted.amount));
                holds(&bench, &case, &*pool, &req, &ran, (quoted.amount, want))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(want),
                    "{what}: received"
                );
                assert_eq!(
                    -ran.outcome.token_delta(&ran.leg.source),
                    i128::from(quoted.amount),
                    "{what}: paid"
                );
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 15, "exact-out swaps to the atom");
}

/// **An exact-out whose output's mint withholds a fee is refused by
/// both**: the program holds the output asked for to what its vault sends.
#[test]
fn an_exact_out_of_a_mint_that_withholds_is_refused_by_both() {
    /// Anchor's `RequireEqViolated`.
    const NOT_EQUAL: u32 = 2_501;
    let mut both = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        for input in [pool.pair().quote.mint, pool.pair().base.mint] {
            if pool.quotes_exact_out(&input) {
                continue;
            }
            let (give, pays) = priced(&fresh, &*pool, &input).expect("a priced way");
            let want = pays / 2;
            assert!(matches!(
                quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST),
                Err(Refusal::Unsupported(_))
            ));
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, give, want, Mode::ExactOut);
            let why = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{name}: {decline}"))
                .outcome
                .err()
                .expect("the program swapped");
            assert!(
                is_the_venues(&why, &program::PROGRAM, NOT_EQUAL),
                "{name}: {why}"
            );
            both += 1;
        }
    }
    assert_eq!(both, 1, "refused by both");
}

/// **A leg for another wallet pays that wallet**, each way.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_all = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(
                MODULE.info().pays_another_wallet(&pair, &input),
                "{name}: {input}"
            );
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let what = format!("{name}: {input} for another wallet");
            let mut bench = fresh.clone();
            let mut req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &fresh.chain(),
                &fresh.clock(),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
            req.recipient = ANOTHER;
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, pays))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let paid = ran.outcome.tokens[&ran.leg.destination]
                .1
                .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
            assert_eq!(paid.owner, ANOTHER, "{what}: whose account was paid");
            assert_eq!(paid.amount, pays, "{what}: what it was paid");
            paid_all += 1;
        }
    }
    assert_eq!(paid_all, 6, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let what = format!("{name}: {amount} of {input}, another payer");
            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let trader = bench.trader;
            let lamports = bench.account(&trader).unwrap().lamports;
            let req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, pays))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                bench.account(&trader).unwrap().lamports,
                lamports,
                "{what}: the trader's lamports"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 6, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut ran_all = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 10_000_000u64, 3_333_333u64),
            (pair.base.mint, 9_000_000, 2_000_000),
        ] {
            let what = format!("{name}: {written} of {input} written over {built_for}");
            let (Ok(_), Ok(other)) = (
                quote(
                    &fresh,
                    &*pool,
                    &input,
                    built_for,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ),
                quote(&fresh, &*pool, &input, written, Mode::ExactIn, Walk::WIDEST),
            ) else {
                continue;
            };
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, written)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (written, other.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(other.amount),
                "{what}: received"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 6, "legs run with another input");
}

/// **A pool whose swaps are disabled is refused by both.**
#[test]
fn a_pool_whose_swaps_are_disabled_is_refused_by_both() {
    let mut both = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let input = pool.pair().quote.mint;
        let amount = 1_000_000;
        let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) else {
            continue;
        };
        let mut bench = fresh.clone();
        let mut account = bench.account(&pool.key()).unwrap();
        account.data[389] |= PoolState::SWAP_DISABLED;
        bench.svm.set_account(pool.key(), account).unwrap();
        let written = MODULE
            .open(&Candidate::account(pool.key()), &bench.chain())
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        trades_by_its_bytes(&MODULE, &bench, &*written, false, &name)
            .unwrap_or_else(|why| panic!("{why}"));
        match quote(
            &bench,
            &*written,
            &input,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        ) {
            Err(Refusal::Inactive(_)) => {}
            other => panic!("{name}: {other:?}"),
        }
        let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        let sent =
            swap(&mut bench, &*pool, &req).unwrap_or_else(|decline| panic!("{name}: {decline}"));
        let why = sent
            .outcome
            .err()
            .unwrap_or_else(|| panic!("{name}: the program swapped"));
        assert!(
            is_the_venues(&why, &MODULE.info().program, NOT_APPROVED),
            "{name}: {why}"
        );
        both += 1;
    }
    assert_eq!(both, 3, "refused by both");
}

/// **The bytes other builds of the program read as a fee are padding to
/// this one**: with a fee mode, a rate of the pool's own and every flag of
/// byte 1,096 on written there, the program pays what it paid before, and
/// the module quotes it.
#[test]
fn the_fee_bytes_of_other_builds_move_no_swap() {
    let mut ran_all = 0;
    for (name, case, fresh) in cases() {
        let plain = open(&fresh, &case);
        let mut bench = fresh.clone();
        let mut account = bench.account(&plain.key()).unwrap();
        account.data[390] = 2;
        account.data[393..397].copy_from_slice(&50_000u32.to_le_bytes());
        account.data[1_096..1_176].fill(0xff);
        bench.svm.set_account(plain.key(), account).unwrap();
        let written = open(&bench, &case);
        for input in [plain.pair().quote.mint, plain.pair().base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*plain, &input) else {
                continue;
            };
            let what = format!("{name}: {amount} of {input}");
            assert_eq!(
                priced(&bench, &*written, &input),
                Some((amount, pays)),
                "{what}"
            );
            let mut bench = bench.clone();
            let req = request(&bench, &*written, &input, amount, pays, Mode::ExactIn);
            let ran = swap(&mut bench, &*written, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(pays),
                "{what}: received"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 6, "swaps");
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// declares them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in cases() {
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
        }
        let ran = case
            .programs
            .get(&info.program)
            .unwrap_or_else(|| panic!("{name}: the venue's program is not in the case"));
        cases_ran.insert((info.program, ran.sha256, ran.deployed_slot));
        assert!(
            info.proved.iter().any(|build| build.program == info.program
                && build.sha256 == ran.sha256
                && build.deployed_slot == ran.deployed_slot),
            "{name}: deployed at {} with SHA-256 {} is not in the module's `proved`",
            ran.deployed_slot,
            ran.sha256_hex()
        );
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
    assert_eq!(images, 15, "images held to the chain's");
    for build in info.proved {
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
}

/// **What each recorded pool says before it is opened** holds against
/// the pool opened from it, and the spot answer against its quotes, on
/// every case.
#[test]
fn the_bytes_and_the_spot_answer_hold_on_every_case() {
    let mut held = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let chain = fresh.chain();
        let clock = fresh.clock();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        held += 1;
    }
    assert_eq!(held, 3, "cases held");
}
