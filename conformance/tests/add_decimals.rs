//! **The Saber (Decimals) module against Saber's `add_decimals` program.**
//!
//! Every recorded wrapper (one of each multiplier the program's wrappers
//! have on chain: ten, a hundred, a thousand and a million) is opened by
//! the module from the bench's accounts. The module quotes, builds, and the
//! program runs what it built. The instruction carries no minimum, so what
//! reaches the trader is compared with the quote at every size.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, quote, recorded, request, short_by_an_atom, swap, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Decline, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_add_decimals::{program, WrapperPool, MODULE};

const CASES: &str = "add-decimals-";

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a wrapper is asked for, each way: whole atoms of the token
/// wrapped, and what is not.
const LADDER: [u64; 10] = [
    1,
    9,
    1_000,
    1_999,
    1_000_000,
    12_345_678,
    1_000_000_000,
    50_000_000_001,
    50_000_000_000_000,
    u64::MAX / 7,
];

/// The pool of a case: the one account of it that is a pool.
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

/// The case's pool, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// What an exact input takes of the trader: all of it to wrap, and to
/// unwrap the whole atoms of the underlying token in it.
fn taken(bench: &Bench, pool: &dyn Pool, input: &Address, amount: u64) -> u64 {
    let state = *WrapperPool::at(pool.key(), &bench.chain()).unwrap().state();
    if *input == state.wrapped {
        amount - amount % state.multiplier
    } else {
        amount
    }
}

/// **A case holds what its trades read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_trade_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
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
    assert_eq!((read, named), (12, 896), "accounts read, accounts named");
}

/// **A trade pays what the module quoted, to the atom**, each way and at
/// every size, on every wrapper, and takes the amount, or to unwrap the
/// whole atoms in it; a request for an atom more has no leg. Where the
/// module has no number the program refuses the trade, or, for less than
/// an atom of the underlying token, runs it and moves nothing.
#[test]
fn a_trade_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut nothing) = (0, 0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    let mut short = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                let mut bench = fresh.clone();
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        let takes = taken(&fresh, &*pool, &input, amount);
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        assert!(
                            matches!(
                                pool.leg(&short_by_an_atom(&req), &bench.chain(), &bench.clock()),
                                Err(Decline::Layout(_))
                            ),
                            "{what}: an atom short"
                        );
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &case, &*pool, &req, &ran, (takes, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(
                            (
                                -ran.outcome.token_delta(&ran.leg.source),
                                ran.outcome.token_delta(&ran.leg.destination)
                            ),
                            (i128::from(takes), i128::from(quoted.amount)),
                            "{what}: paid and received"
                        );
                        assert_eq!(
                            ran.leg.amount_in_at.is_some(),
                            takes == amount,
                            "{what}: a place for the input where all of it is taken"
                        );
                        let units = ran.leg_units();
                        let declared = u64::from(ran.leg.compute_units);
                        if declared * 5 < units * 6 {
                            short.push(format!("{what}: burnt {units} of the {declared} declared"));
                        }
                        least = least.min(units);
                        most = most.max(units);
                        println!(
                            "ROW {name} {} {amount} {} {}",
                            input == pair.base.mint,
                            quoted.amount,
                            quoted.fee_amount
                        );
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let req = request(&bench, &*pool, &input, amount, 0, Mode::ExactIn);
                        let sent = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                        println!("ROW {name} {} {amount} no_depth", input == pair.base.mint);
                        if input == pair.base.mint && taken(&fresh, &*pool, &input, amount) == 0 {
                            let ran = sent.ran().unwrap_or_else(|why| panic!("{what}: {why}"));
                            assert_eq!(
                                (
                                    ran.outcome.token_delta(&ran.leg.source),
                                    ran.outcome.token_delta(&ran.leg.destination)
                                ),
                                (0, 0),
                                "{what}: a trade of less than an atom"
                            );
                            nothing += 1;
                        } else {
                            assert!(
                                sent.outcome.err().is_some(),
                                "{what}: the module refuses and the program ran"
                            );
                            refused += 1;
                        }
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("a trade burnt {least} to {most} compute units");
    assert_eq!(
        short,
        Vec::<String>::new(),
        "trades that burnt more than a fifth under what their leg declares"
    );
    assert_eq!(
        (ran_all, refused, nothing),
        (59, 11, 10),
        "trades to the atom, refused by both, of less than an atom"
    );
}

/// **The program pays the wallet that signs**, both ways: a leg for
/// another wallet is declined, and the same trade with its destination
/// moved to that wallet's account is refused by the program.
#[test]
fn a_leg_for_another_wallet_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input} for another wallet");
            assert!(!MODULE.info().pays_another_wallet(&pair, &input), "{what}");
            let mut bench = fresh.clone();
            let amount = 1_000_000;
            let pays = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why}"))
                .amount;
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
            let mut leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            req.recipient = ANOTHER;
            assert!(
                matches!(
                    pool.leg(&req, &fresh.chain(), &fresh.clock()),
                    Err(Decline::Recipient(_))
                ),
                "{what}"
            );
            let (gives, output) = (pair.side(&input).unwrap(), pair.other(&input).unwrap());
            let theirs =
                dad_token::pda::ata(&ANOTHER, &output.token_program, &output.mint).unwrap();
            for meta in &mut leg.swap.accounts {
                if meta.pubkey == leg.destination {
                    meta.pubkey = theirs;
                }
            }
            leg.destination = theirs;
            leg.token_accounts[1].address = theirs;
            leg.token_accounts[1].owner = ANOTHER;
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &gives.token_program, amount)
                .unwrap();
            assert!(bench.run(&leg).is_err(), "{what}: the program ran it");
            refused += 1;
        }
    }
    assert_eq!(refused, 8, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the trade's amounts the trader's.
#[test]
fn a_trade_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let amount = 1_000_000;
            let what = format!("{name}: {amount} of {input}, another payer");
            let pays = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why}"))
                .amount;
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
    assert_eq!(ran_all, 8, "trades another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program trades, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let (built_for, written) = (9_000_000, 2_000_000);
            let what = format!("{name}: {written} of {input} written over {built_for}");
            let pays = quote(&fresh, &*pool, &input, written, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why}"))
                .amount;
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, written)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (written, pays))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                (
                    -ran.outcome.token_delta(&ran.leg.source),
                    ran.outcome.token_delta(&ran.leg.destination)
                ),
                (i128::from(written), i128::from(pays)),
                "{what}: paid and received"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 8, "legs run with another input");
}

/// **A frozen vault stops the wrapper, for the module and for the
/// program**, both ways.
#[test]
fn a_frozen_vault_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let vault = pool.reads(&pair.base.mint, Walk::WIDEST, &fresh.chain())[0];
        let mut frozen = fresh.clone();
        let mut account = frozen.account(&vault).unwrap();
        account.data[108] = 2;
        frozen.svm.set_account(vault, account).unwrap();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: the vault frozen, {input} in");
            assert!(
                matches!(
                    quote(
                        &frozen,
                        &*pool,
                        &input,
                        1_000_000,
                        Mode::ExactIn,
                        Walk::WIDEST
                    ),
                    Err(Refusal::Inactive(_))
                ),
                "{what}"
            );
            let req = request(&frozen, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
            let mut bench = frozen.clone();
            let sent = swap(&mut bench, &*pool, &req).unwrap();
            assert!(sent.outcome.err().is_some(), "{what}: the program ran it");
            refused += 1;
        }
    }
    assert_eq!(refused, 8, "trades refused by both");
}

/// **The supply of the wrapped token stops a deposit at one atom, for the
/// module and for the program**: the mint is written with room for exactly
/// a thousand atoms of the underlying token.
#[test]
fn a_full_supply_stops_both_at_one_atom() {
    let mut held = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let state = *WrapperPool::at(pool.key(), &fresh.chain()).unwrap().state();
        let mut full = fresh.clone();
        let mut mint = full.account(&state.wrapped).unwrap();
        let supply = u64::MAX - 1_000 * state.multiplier;
        mint.data[36..44].copy_from_slice(&supply.to_le_bytes());
        full.svm.set_account(state.wrapped, mint).unwrap();
        for (amount, fits) in [(1_000, true), (1_001, false)] {
            let what = format!("{name}: {amount} with room for 1,000");
            let quoted = quote(
                &full,
                &*pool,
                &state.underlying,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert_eq!(quoted.is_ok(), fits, "{what}");
            let mut bench = full.clone();
            let req = request(&bench, &*pool, &state.underlying, amount, 1, Mode::ExactIn);
            let sent = swap(&mut bench, &*pool, &req).unwrap();
            assert_eq!(sent.outcome.err().is_none(), fits, "{what}: the program");
            held += 1;
        }
    }
    assert_eq!(held, 8);
}

/// **A wrapper's account is told for what it is by this module alone.**
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_saber::MODULE,
        &dad_venue_fluxbeam::MODULE,
        &dad_venue_raydium_v4::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("add-decimals-usdc").remove(0);
    let account = &case.accounts[&pool_of(&case)];
    let roles: Vec<(Address, Role)> = registry
        .roles(&account.owner, &account.data)
        .map(|(venue, role)| (venue.info().program, role))
        .collect();
    assert_eq!(roles, [(program::PROGRAM, Role::Pool)]);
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
    assert_eq!(images, 16, "images held to the chain's");
    for build in info.proved {
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
    assert_eq!(
        (info.proved.len(), cases_ran.len()),
        (1, 1),
        "builds the module names, builds the cases ran"
    );
}

/// **What each recorded pool says before it is opened** holds against
/// the pool opened from it, and the spot answer against its quotes, on
/// every case.
#[test]
fn the_bytes_and_the_spot_answer_hold_on_every_case() {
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
