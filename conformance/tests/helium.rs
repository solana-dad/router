//! **The Helium module against its program.**
//!
//! The two treasuries, MOBILE's and IOT's, opened by the module from the
//! bench's accounts: the module quotes, builds, and the program runs what
//! it built. The program ignores the least output it is given, so what is
//! received is compared with the quote.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, quote, recorded, request, swap, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Decline, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_helium::program::{BREAKER_PROGRAM, BREAKER_SEED, PROGRAM};
use dad_venue_helium::MODULE;

const CASES: &str = "helium-";

/// The breaker's own error for a payment over its threshold.
const TRIGGERED: u32 = 6000;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a treasury is asked for.
const LADDER: [u64; 8] = [
    1,
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    1_000_000_000_000,
    100_000_000_000_000,
    1_000_000_000_000_000,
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

/// The case's treasury, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The mint that goes in, and the one that comes out.
fn redeemed(pool: &dyn Pool) -> Address {
    pool.pair().base.mint
}

fn paid_in(pool: &dyn Pool) -> Address {
    pool.pair().quote.mint
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        {
            let input = redeemed(&*pool);
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000, 1, Mode::ExactIn);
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
    println!("COUNT accounts read {read}, named {named}");
    assert_eq!((read, named), (6, 272), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, at
/// every size: the destination receives the quote and the source loses
/// the amount. Where the module has no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    // The swaps that burnt more than a fifth under what their leg
    // declares, and those that burnt more than it: none.
    let mut short = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        {
            let input = redeemed(&*pool);
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!(quoted.fee_amount, 0, "{what}");
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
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
                        let declared = u64::from(ran.leg.compute_units);
                        if declared * 5 < units * 6 || declared < units {
                            short.push(format!("{what}: burnt {units} of the {declared} declared"));
                        }
                        least = least.min(units);
                        most = most.max(units);
                        println!("{what}: {} out, burnt {units} of {declared}", quoted.amount);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let mut bench = fresh.clone();
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran();
                        // The program pays nothing for too little.
                        if let Ok(ran) = ran {
                            let pays = ran.outcome.token_delta(&ran.leg.destination);
                            assert_eq!(pays, 0, "{what}: no price, and the program paid");
                        }
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!(
        "COUNT a swap burnt {least} to {most} compute units; ran {ran_all}, refused {refused}"
    );
    assert_eq!(
        short,
        Vec::<String>::new(),
        "swaps whose declaration is off"
    );
    assert_eq!(
        (ran_all, refused),
        (14, 2),
        "swaps to the atom, refused or paid nothing"
    );
}

/// The first amount of the ladder the pool prices for `input` from a
/// thousand atoms up, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER[1..].iter().find_map(|amount| {
        quote(bench, pool, input, *amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (*amount, quoted.amount))
    })
}

/// **The program pays any wallet's account**: a leg for another wallet pays
/// it what the pool quoted.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_to = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let (pair, input) = (pool.pair(), redeemed(&*pool));
        let what = format!("{name}: {input} for another wallet");
        assert!(MODULE.info().pays_another_wallet(&pair, &input), "{what}");
        let (amount, pays) = priced(&fresh, &*pool, &input).expect("a price");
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
        let account = bench.account(&ran.leg.destination).unwrap();
        let account = dad_token::account::decode(&account.data, &account.owner).unwrap();
        assert_eq!(account.owner, ANOTHER, "{what}");
        let received = ran.outcome.token_delta(&ran.leg.destination);
        assert_eq!(received, i128::from(pays), "{what}");
        paid_to += 1;
    }
    assert_eq!(paid_to, 2, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing: the
/// leg declares no rent, and the trader has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        {
            let input = redeemed(&*pool);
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
    assert_eq!(ran_all, 2, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        {
            let (input, built_for, written) = (redeemed(&*pool), 10_000_000u64, 3_333_333u64);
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
                no_price += 1;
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
                "{what}: received against the quote of what was written"
            );
            assert_eq!(
                -ran.outcome.token_delta(&ran.leg.source),
                i128::from(written),
                "{what}: paid"
            );
            ran_all += 1;
        }
    }
    println!("COUNT written {ran_all}, no price {no_price}");
    assert_eq!(
        (ran_all, no_price),
        (2, 0),
        "legs run with another input, without a price"
    );
}

/// **There is no way back**: the module neither quotes nor builds HNT in.
#[test]
fn hnt_is_not_swapped_back() {
    const AMOUNT: u64 = 1_000_000;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let hnt = paid_in(&*pool);
        let answer = quote(&fresh, &*pool, &hnt, AMOUNT, Mode::ExactIn, Walk::WIDEST);
        assert!(matches!(answer, Err(Refusal::Unsupported(_))), "{name}");
        let req = request(&fresh, &*pool, &hnt, AMOUNT, 1, Mode::ExactIn);
        let leg = pool.leg(&req, &fresh.chain(), &fresh.clock());
        assert!(matches!(leg, Err(Decline::Layout(_))), "{name}");
    }
}

/// **The breaker holds back the same redemption in both**: of a threshold
/// that one redemption fills, the same again is refused at once and runs
/// when the window has gone by, and half of it when half has.
#[test]
fn the_breaker_lets_out_what_the_module_says() {
    const AMOUNT: u64 = 1_000_000_000_000;
    for (name, case, fresh) in recorded(CASES) {
        let mut bench = fresh.clone();
        let pool = open(&bench, &case);
        let input = redeemed(&*pool);
        let holding = pool.reads(&input, Walk::WIDEST, &bench.chain())[0];
        let seeds = [BREAKER_SEED, holding.as_ref()];
        let at = dad_token::pda::find(&seeds, &BREAKER_PROGRAM).unwrap().0;
        let ask = |bench: &Bench, amount| {
            quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .map(|quoted| quoted.amount)
        };
        let whole = ask(&bench, AMOUNT).unwrap();
        // An absolute threshold, a window of a hundred seconds, nothing
        // out yet.
        let mut breaker = bench.account(&at).unwrap();
        breaker.data[104..112].copy_from_slice(&100u64.to_le_bytes());
        breaker.data[112] = 1;
        breaker.data[113..121].copy_from_slice(&whole.to_le_bytes());
        breaker.data[121..129].copy_from_slice(&0u64.to_le_bytes());
        bench.svm.set_account(at, breaker).unwrap();

        let run = |bench: &mut Bench, amount: u64| {
            let quoted = ask(bench, amount);
            let req = request(bench, &*pool, &input, amount, 1, Mode::ExactIn);
            let ran = swap(bench, &*pool, &req).unwrap().ran();
            match (quoted, ran) {
                (Ok(pays), Ok(ran)) => {
                    let received = ran.outcome.token_delta(&ran.leg.destination);
                    assert_eq!(received, i128::from(pays), "{name}: {amount}");
                    true
                }
                (Err(Refusal::NoDepth), Err(why)) => {
                    assert!(why.contains(&format!("{TRIGGERED:#x}")), "{name}: {why}");
                    false
                }
                (quoted, ran) => panic!("{name}: {amount}: {quoted:?}, {:?}", ran.err()),
            }
        };
        assert!(run(&mut bench, AMOUNT), "{name}");
        assert!(!run(&mut bench, AMOUNT), "{name}: again");
        bench.advance(50);
        assert!(
            !run(&mut bench, AMOUNT / 2 + 1_000_000),
            "{name}: half gone"
        );
        assert!(run(&mut bench, AMOUNT / 2 - 1_000_000), "{name}: half gone");
        bench.advance(100);
        assert!(run(&mut bench, AMOUNT / 2), "{name}: all gone");
    }
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_stabble_stable::MODULE,
        &dad_venue_saber::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("helium-mobile").remove(0);
    let key = pool_of(&case);
    let account = &case.accounts[&key];
    let roles: Vec<(Address, Role)> = registry
        .roles(&account.owner, &account.data)
        .map(|(venue, role)| (venue.info().program, role))
        .collect();
    assert_eq!(roles, [(PROGRAM, Role::Pool)]);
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
        for program in std::iter::once(info.program).chain(info.also_loads.iter().map(|(p, _)| *p))
        {
            let ran = case
                .programs
                .get(&program)
                .unwrap_or_else(|| panic!("{name}: {program} is not in the case"));
            cases_ran.insert((program, ran.sha256, ran.deployed_slot));
            assert!(
                info.proved.iter().any(|build| build.program == program
                    && build.sha256 == ran.sha256
                    && build.deployed_slot == ran.deployed_slot),
                "{name}: {program} deployed at {} with SHA-256 {} is not in the module's `proved`",
                ran.deployed_slot,
                ran.sha256_hex()
            );
        }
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
    println!("COUNT images {images}");
    assert_eq!(images, 10, "images held to the chain's");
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
        (2, 2),
        "builds the module names, builds the cases ran"
    );
}
