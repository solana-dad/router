//! **The Stabble Weighted Swap module against stabble's weighted-swap
//! program.**
//!
//! Every recorded pool (JUP against another coin at 80/20, USDC against
//! SOL at 80/20, SOL against USDC at 50/50, USDC against SOL at 20/80, a
//! pool of a fee of 0.01%, a stock of Token-2022 against USDC, an empty
//! pool of 25/75, and each two tokens of a pool of three and of three
//! pools of four) is opened by the module from the bench's
//! accounts. The module quotes, builds, and the program runs what it built
//! with a slippage of zero: a quote one atom above what the program pays
//! reverts, one atom below fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::pairs::held_by;
use dad_conformance::proof::{
    a_paused_mint_is_refused, holds, names, one_atom_short, quote, recorded, request, swap,
    unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_stabble_weighted::accounts::PoolState;
use dad_venue_stabble_weighted::{program, MODULE};

// COUNTS

const SLIPPAGE_CODE: u32 = 6000;
const READ_NAMED: (usize, usize) = (58, 9856);
const RAN_REFUSED: (usize, usize) = (186, 262);
const ANOTHER_WALLET: usize = 54;
const WRITTEN: (usize, usize) = (46, 10);
const IMAGES: usize = 55;

const CASES: &str = "stabble-weighted-";

/// The program's own error for an output under its minimum.
const EXCEEDED_SLIPPAGE: u32 = SLIPPAGE_CODE;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 8] = [
    1,
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
    50_000_000_000_000,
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

/// Every pair of the pool of every case, opened from a bench of its own.
fn pools() -> Vec<(String, Case, Bench, Arc<dyn Pool>)> {
    let mut all = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        for candidate in held_by(&MODULE, &case, &pool_of(&case)) {
            let pool = MODULE
                .open(&candidate, &fresh.chain())
                .unwrap_or_else(|refusal| panic!("{name}: {candidate:?}: {refusal}"));
            all.push((name.clone(), case.clone(), fresh.clone(), pool));
        }
    }
    all
}

/// The case's pool of two, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh, pool) in pools() {
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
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
    assert_eq!((read, named), READ_NAMED, "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the destination receives the quote, the
/// source loses the amount, and the same swap asked for one atom more is
/// refused by the program for its limit. Where the module has no number,
/// the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    // The swaps that burnt more than a fifth under what their leg
    // declares, and those that burnt more than it: none.
    let mut short = Vec::new();
    for (name, case, fresh, pool) in pools() {
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!(
                            Some(quoted.fee_mint),
                            pair.other(&input).map(|s| s.mint),
                            "{what}"
                        );
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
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
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .err();
                        assert!(
                            why.is_some(),
                            "{what}: the module has no price and the program ran it"
                        );
                        println!("{what}: refused by both: {}", why.unwrap());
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
        RAN_REFUSED,
        "swaps to the atom, refused by both"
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

/// **A leg for another wallet pays that wallet**, each way: the program
/// pays into the token account its instruction names, whoever owns it;
/// and what the descriptor says of the venue holds on it.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_all = 0;
    for (name, case, fresh, pool) in pools() {
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(
                MODULE.info().pays_another_wallet(&pair, &input),
                "{name}: {input}"
            );
            let what = format!("{name}: {input} for another wallet");
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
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
            one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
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
    println!("COUNT legs for another wallet {paid_all}");
    assert_eq!(paid_all, ANOTHER_WALLET, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing: the
/// leg declares no rent, and the trader has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh, pool) in pools() {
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
    assert_eq!(ran_all, ANOTHER_WALLET, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh, pool) in pools() {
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
        WRITTEN,
        "legs run with another input, without a price"
    );
}

/// **A paused pool trades for neither**: each recorded pool written
/// paused is `inactive` for the module and its legs declined, and the
/// swap built while it traded is refused by the program.
#[test]
fn a_paused_pool_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh, pool) in pools() {
        let pair = pool.pair();
        let mut paused = fresh.clone();
        let mut account = paused.account(&pool.key()).unwrap();
        account.data[PoolState::ACTIVE_AT] = 0;
        assert_eq!(MODULE.trading(Role::Pool, &account.data), Some(false));
        paused.svm.set_account(pool.key(), account).unwrap();
        let stopped = pool.reopen(&paused.chain()).unwrap().unwrap();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: paused, {input} in");
            assert!(
                matches!(
                    quote(
                        &paused,
                        &*stopped,
                        &input,
                        1_000_000,
                        Mode::ExactIn,
                        Walk::WIDEST
                    ),
                    Err(Refusal::Inactive(_))
                ),
                "{what}"
            );
            let req = request(&fresh, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
            assert!(
                stopped.leg(&req, &paused.chain(), &paused.clock()).is_err(),
                "{what}"
            );
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let side = pair.side(&input).unwrap();
            let trader = paused.trader;
            paused
                .fund(&trader, &input, &side.token_program, 1_000_000)
                .unwrap();
            let why = paused.clone().run(&leg).err();
            assert!(why.is_some(), "{what}: the program ran it");
            println!("{what}: {}", why.unwrap());
            refused += 1;
        }
    }
    assert!(refused > 0);
}

/// **A mint its issuer pauses trades for neither**, each way.
#[test]
fn a_paused_mint_is_refused_by_both() {
    let (_, case, fresh) = recorded("stabble-weighted-xstock").remove(0);
    let pool = open(&fresh, &case);
    assert_eq!(a_paused_mint_is_refused(&fresh, &*pool, 10_000), Ok(2));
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
    let (_, case, _) = recorded("stabble-weighted-80-20").remove(0);
    let key = pool_of(&case);
    let account = &case.accounts[&key];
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
    assert_eq!(images, IMAGES, "images held to the chain's");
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

/// **A pool of 25/75 pays its quote to the atom**: the recorded pool is
/// empty, so its account is written with ten SOL against 1,500 USDC, which
/// the vault the pools share holds. SOL in raises the base to a third, in
/// the binary fixed point, root by root; USDC in, to three.
#[test]
fn a_pool_of_a_quarter_and_three_quarters_pays_its_quote() {
    let (_, case, mut written) = recorded("stabble-weighted-25-75").remove(0);
    let key = pool_of(&case);
    let mut account = written.account(&key).unwrap();
    let state = PoolState::decode(&account.data, 0).unwrap();
    let sol: Address = "So11111111111111111111111111111111111111112"
        .parse()
        .unwrap();
    assert_eq!(state.a.mint, sol);
    assert_eq!((state.a.weight, state.b.weight), (250_000_000, 750_000_000));
    let balance_of = |at: usize, atoms: u64, factor: u64| (at + 42, atoms * factor);
    for (at, balance) in [
        balance_of(PoolState::MINT_A_AT, 10_000_000_000, state.a.factor),
        balance_of(PoolState::MINT_B_AT, 1_500_000_000, state.b.factor),
    ] {
        account.data[at..at + 8].copy_from_slice(&balance.to_le_bytes());
    }
    written.svm.set_account(key, account).unwrap();
    let pool = open(&written, &case);
    let pair = pool.pair();
    let mut ran_all = 0;
    for (input, amount) in [
        (pair.base.mint, 1_000_000),
        (pair.base.mint, 2_000_000_000),
        (pair.quote.mint, 1_000_000),
        (pair.quote.mint, 300_000_000),
    ] {
        let what = format!("{amount} of {input}");
        let quoted = quote(
            &written,
            &*pool,
            &input,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let mut bench = written.clone();
        let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(quoted.amount),
            "{what}"
        );
        let units = ran.leg_units();
        assert!(
            units <= u64::from(ran.leg.compute_units),
            "{what}: burnt {units}"
        );
        println!(
            "{what}: {} out, burnt {units} of {}",
            quoted.amount, ran.leg.compute_units
        );
        ran_all += 1;
    }
    assert_eq!(ran_all, 4);
}
