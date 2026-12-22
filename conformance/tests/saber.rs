//! **The Saber module against Saber's StableSwap program.**
//!
//! Every recorded pool (USDC against USDT at an amplification of 5,000,
//! one of 992 million against less than one, one whose SOL side is a third
//! of a thousandth, pools of nine and of eight decimals, one of an
//! amplification of one and a fee of 6% half the admin's, and a paused one)
//! is opened by the module from the bench's accounts. The module quotes,
//! builds, and the program runs what it built with a slippage of zero: a
//! quote one atom above what the program pays reverts, one atom below
//! fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_an_error_of, names, one_atom_short, quote, recorded, request, swap, unaccounted,
    with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_saber::{program, SaberPool, MODULE};

const CASES: &str = "saber-";

/// The program's own error for an output under its minimum
/// (`SwapError::ExceededSlippage`).
const EXCEEDED_SLIPPAGE: u32 = 17;
/// The program's error for a paused pool (`SwapError::IsPaused`).
const IS_PAUSED: u32 = 22;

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

/// The case of a paused pool.
const PAUSED: &str = "saber-paused";

/// The cases whose pool trades.
fn priced_cases() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(name, _, _)| name != PAUSED)
        .collect()
}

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

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            if name == PAUSED {
                continue;
            }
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
    assert_eq!((read, named), (42, 1_536), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the destination receives the quote, the
/// source loses the amount, and the same swap asked for one atom more is
/// refused by the program for its limit. Where the module has no number,
/// the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut beyond) = (0, 0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    // The swaps that burnt more than a fifth under what their leg
    // declares, and those that burnt more than it: none.
    let mut short = Vec::new();
    for (name, case, fresh) in priced_cases() {
        let pool = open(&fresh, &case);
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
                        // The row `venues/saber/tests/data/swaps.in` keeps.
                        println!(
                            "ROW {name} {} {amount} {} {}",
                            input == pair.base.mint,
                            quoted.amount,
                            quoted.fee_amount
                        );
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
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
                        println!("{what}: refused by both ({why})");
                        println!("ROW {name} {} {amount} no_depth", input == pair.base.mint);
                        refused += 1;
                    }
                    Err(Refusal::Unsupported(why)) => {
                        println!("{what}: beyond a transaction ({why})");
                        println!(
                            "ROW {name} {} {amount} unsupported",
                            input == pair.base.mint
                        );
                        beyond += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("beyond a transaction {beyond}");
    println!("a swap burnt {least} to {most} compute units; ran {ran_all}, refused {refused}");
    assert_eq!(
        short,
        Vec::<String>::new(),
        "swaps whose declaration is off"
    );
    assert_eq!(
        (ran_all, refused, beyond),
        (76, 7, 13),
        "swaps to the atom, refused by both, beyond a transaction"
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
    for (name, case, fresh) in priced_cases() {
        let pool = open(&fresh, &case);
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
    assert_eq!(paid_all, 10, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing: the
/// leg declares no rent, and the trader has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in priced_cases() {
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
    assert_eq!(ran_all, 10, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in priced_cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 10_000u64, 3_333u64),
            (pair.base.mint, 9_000, 2_000),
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
    assert_eq!(
        (ran_all, no_price),
        (10, 2),
        "legs run with another input, without a price"
    );
}

/// **A paused pool trades for neither**: the module's quotes are
/// `inactive` and its legs declined, and a swap built as if it traded is
/// refused by the program for the pause.
#[test]
fn a_paused_pool_is_refused_by_both() {
    let (name, case, fresh) = recorded(PAUSED).remove(0);
    let pool = open(&fresh, &case);
    let pair = pool.pair();
    let account = &case.accounts[&pool.key()];
    assert_eq!(MODULE.trading(Role::Pool, &account.data), Some(false));
    let mut refused = 0;
    for input in [pair.quote.mint, pair.base.mint] {
        let what = format!("{name}: {input}");
        assert!(
            matches!(
                quote(
                    &fresh,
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
        let req = request(&fresh, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
        assert!(
            pool.leg(&req, &fresh.chain(), &fresh.clock()).is_err(),
            "{what}"
        );
        // The swap as the module would build it on the same pool unpaused.
        let mut unpaused = fresh.clone();
        let mut written = unpaused.account(&pool.key()).unwrap();
        written.data[1] = 0;
        unpaused.svm.set_account(pool.key(), written).unwrap();
        let trading = MODULE
            .open(&Candidate::account(pool.key()), &unpaused.chain())
            .unwrap();
        let leg = trading
            .leg(&req, &unpaused.chain(), &unpaused.clock())
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let side = pair.side(&input).unwrap();
        let mut bench = fresh.clone();
        let trader = bench.trader;
        bench
            .fund(&trader, &input, &side.token_program, 1_000_000)
            .unwrap();
        let why = bench
            .run(&leg)
            .err()
            .unwrap_or_else(|| panic!("{what}: ran"));
        assert!(
            why.to_string().contains(&format!("Custom({IS_PAUSED})")),
            "{what}: {why}"
        );
        refused += 1;
    }
    assert_eq!(refused, 2);
}

/// **A frozen vault stops the pool, for the module and for the program.**
/// Each vault of the USDC pool is written frozen: no quote either way,
/// and the swap built while it traded is refused by the token program.
#[test]
fn a_frozen_vault_is_refused_by_both() {
    let (name, case, fresh) = recorded("saber-usdc-usdt").remove(0);
    let pool = open(&fresh, &case);
    let pair = pool.pair();
    let vaults = pool.reads(&pair.base.mint, Walk::WIDEST, &fresh.chain());
    let mut refused = 0;
    for vault in &vaults[..2] {
        let mut frozen = fresh.clone();
        let mut account = frozen.account(vault).unwrap();
        account.data[108] = 2;
        frozen.svm.set_account(*vault, account).unwrap();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {vault} frozen, {input} in");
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
            let req = request(&fresh, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let side = pair.side(&input).unwrap();
            let trader = frozen.trader;
            frozen
                .fund(&trader, &input, &side.token_program, 1_000_000)
                .unwrap();
            let why = frozen.clone().run(&leg).err();
            assert!(why.is_some(), "{what}: the program ran it");
            refused += 1;
        }
    }
    assert_eq!(refused, 4, "swaps refused by both");
}

/// **An admin-fee account the program cannot pay stops that direction,
/// for the module and for the program**: closed, the output's quotes are
/// refused, and the swap built while it stood is refused on chain, though
/// the admin's share of the fee is nothing.
#[test]
fn a_closed_admin_fee_account_is_refused_by_both() {
    let (name, case, fresh) = recorded("saber-usdc-usdt").remove(0);
    let pool = open(&fresh, &case);
    let pair = pool.pair();
    let typed = SaberPool::at(pool.key(), &fresh.chain()).unwrap();
    let mut refused = 0;
    for input in [pair.quote.mint, pair.base.mint] {
        let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
        let admin = reads[2];
        let out = if input == typed.state().a.mint {
            typed.state().b
        } else {
            typed.state().a
        };
        assert_eq!(admin, out.admin_fees);
        let what = format!("{name}: {admin} closed, {input} in");
        let mut closed = fresh.clone();
        let mut account = closed.account(&admin).unwrap();
        account.data = vec![];
        account.owner = Address::default();
        closed.svm.set_account(admin, account).unwrap();
        assert!(
            quote(
                &closed,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST
            )
            .is_err(),
            "{what}"
        );
        let req = request(&fresh, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
        let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
        let side = pair.side(&input).unwrap();
        let trader = closed.trader;
        closed
            .fund(&trader, &input, &side.token_program, 1_000_000)
            .unwrap();
        assert!(closed.run(&leg).is_err(), "{what}: the program ran it");
        refused += 1;
    }
    assert_eq!(refused, 2);
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_fluxbeam::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
        &dad_venue_raydium_v4::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("saber-usdc-usdt").remove(0);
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
    assert_eq!(images, 28, "images held to the chain's");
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
    assert_eq!(held, 7, "cases held");
}
