//! **The Perena module against Perena's Numeraire program.**
//!
//! Every pool that trades (USDC against USDG, FDUSD, MOVEUSD, wM and AUSD,
//! and the three pairs of USDC, USDT and PYUSD) is opened by the module from
//! the bench's accounts. The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison; the same of an output pinned.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::pairs::held_by;
use dad_conformance::proof::{
    holds, names, one_atom_short, quote, recorded, request, swap, unaccounted, venue_refuses,
    with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_perena::accounts::PoolState;
use dad_venue_perena::{program, MODULE};

// COUNTS

const SLIPPAGE_CODE: u32 = 6018;
const READ_NAMED: (usize, usize) = (26, 2304);
const RAN_REFUSED: (usize, usize) = (54, 74);
const ANOTHER_WALLET: usize = 15;
const WRITTEN: (usize, usize) = (12, 4);
const IMAGES: usize = 24;
const PINNED: (usize, usize) = (101, 59);

/// The program's own error for an input over its maximum.
const EXCEEDED_INPUT: u32 = 6017;

const CASES: &str = "perena-";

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
                        assert_eq!(quoted.fee_mint, input, "{what}");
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

/// **A swap with its output pinned takes what the module quoted, to the
/// atom**, and delivers the output exactly; the same swap allowed one atom
/// less is refused by the program for its limit. Where the module has no
/// number, the program refuses the swap.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh, pool) in pools() {
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for out in LADDER.into_iter().chain([2, 3]) {
                let what = format!("{name}: {out} for {input}");
                let mut bench = fresh.clone();
                let mut req = request(&bench, &*pool, &input, 1 << 40, out, Mode::ExactOut);
                match quote(&fresh, &*pool, &input, out, Mode::ExactOut, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!(quoted.fee_mint, input, "{what}");
                        req.amount_in = quoted.amount - 1;
                        let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                        venue_refuses(&fresh, &*pool, &req, &leg, EXCEEDED_INPUT)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        req.amount_in = quoted.amount;
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        holds(&bench, &case, &*pool, &req, &ran, (quoted.amount, out))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(
                            (
                                -ran.outcome.token_delta(&ran.leg.source),
                                ran.outcome.token_delta(&ran.leg.destination)
                            ),
                            (i128::from(quoted.amount), i128::from(out)),
                            "{what}: paid and received"
                        );
                        let units = ran.leg_units();
                        println!("{what}: {} in, burnt {units}", quoted.amount);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .err();
                        assert!(why.is_some(), "{what}: the program ran it");
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("COUNT pinned: ran {ran_all}, refused {refused}");
    assert_eq!((ran_all, refused), PINNED, "pinned swaps, refused by both");
}

/// **The most a pool takes is the most the program takes, to the atom**,
/// each way: the largest input the module prices runs, and one atom more
/// is refused by both.
#[test]
fn the_last_atom_of_a_reserve_is_the_programs() {
    for (name, _, fresh, pool) in pools() {
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let priced =
                |amount| quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_ok();
            // The smallest amounts pay nothing: from the first priced up,
            // every amount is, to the last.
            let first = (0..10).map(|n| 1 << n).find(|amount| priced(*amount));
            let Some(mut most) = first else {
                panic!("{name}: {input}: no amount is priced")
            };
            let mut over = 1u64 << 50;
            while over - most > 1 {
                let middle = most + (over - most) / 2;
                if priced(middle) {
                    most = middle;
                } else {
                    over = middle;
                }
            }
            for (amount, runs) in [(most, true), (over, false)] {
                let mut bench = fresh.clone();
                let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                let ran = swap(&mut bench, &*pool, &req).unwrap().ran();
                assert_eq!(
                    ran.is_ok(),
                    runs,
                    "{name}: {amount} of {input}, the most is {most}: {:?}",
                    ran.err()
                );
            }
        }
    }
}

/// **A paused pool trades for neither**: each recorded pool written
/// paused is `inactive` for the module and its legs declined, and the
/// swap built while it traded is refused by the program. A status with
/// its first bit down trades, whatever the others say.
#[test]
fn a_paused_pool_is_refused_by_both() {
    for (name, _, fresh, pool) in pools() {
        let input = pool.pair().base.mint;
        for status in [1u8, 119, 0, 16, 118] {
            let what = format!("{name}: status {status}");
            let paused = status & 1 != 0;
            let mut bench = fresh.clone();
            let mut account = bench.account(&pool.key()).unwrap();
            account.data[PoolState::STATUS_AT] = status;
            assert_eq!(
                MODULE.trading(Role::Pool, &account.data),
                Some(!paused),
                "{what}"
            );
            bench.svm.set_account(pool.key(), account).unwrap();
            let written = pool.reopen(&bench.chain()).unwrap().unwrap();
            let amount = 50;
            let answer = quote(
                &bench,
                &*written,
                &input,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert_eq!(
                matches!(answer, Err(Refusal::Inactive(_))),
                paused,
                "{what}: {answer:?}"
            );
            let req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
            assert_eq!(
                written.leg(&req, &bench.chain(), &bench.clock()).is_err(),
                paused,
                "{what}"
            );
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let side = pool.pair().side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, amount)
                .unwrap();
            assert_eq!(bench.run(&leg).is_err(), paused, "{what}");
        }
    }
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_stableswap::MODULE,
        &dad_venue_stabble_stable::MODULE,
        &dad_venue_saber::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("perena-usdc-usdg").remove(0);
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
        (1, 1),
        "builds the module names, builds the cases ran"
    );
}
