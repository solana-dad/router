//! **The Voltr module against its program.**
//!
//! Vaults opened by the module from the bench's accounts: one with no
//! charge, with a charge on both ways, with a yearly fee owed, with a
//! profit given out over time, of a Token-2022 asset, and one whose
//! withdrawals wait. The module quotes, builds, and the program runs what
//! it built. Neither instruction carries a minimum, so what is received is
//! compared with the quote, and a leg asked for an atom more is declined.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, quote, recorded, request, swap, unaccounted, with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Decline, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_voltr::accounts::Vault;
use dad_venue_voltr::{program, MODULE};

const CASES: &str = "voltr-";

const READ_NAMED: (usize, usize) = (44, 2_184);
const RAN_REFUSED: (usize, usize) = (51, 75);
const OTHER_WALLET: usize = 12;
const OTHER_PAYER: usize = 12;
const WRITTEN: (usize, usize) = (12, 2);
const VAULTS_THAT_PAY: usize = 5;
const LATER: (usize, usize) = (45, 25);
const IMAGES: usize = 28;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a vault is asked for, each way, up to over its cap and over
/// what it holds idle.
const LADDER: [u64; 9] = [
    1,
    999,
    1_000_000,
    1_000_000_007,
    50_000_000_000,
    3_000_000_000_000,
    400_000_000_000_000,
    1_000_000_000_000_000,
    1_000_000_000_000_000_000,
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

/// The case's vault, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The two mints a swap of the pool may give.
fn ways(pool: &dyn Pool) -> [Address; 2] {
    let pair = pool.pair();
    [pair.quote.mint, pair.base.mint]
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
        for input in ways(&*pool) {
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
/// source loses the amount, and a leg asked for one atom more is
/// declined. Where the module has no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    // The swaps that burnt more than a fifth under what their leg
    // declares, and those that burnt more than it: none.
    let mut short = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for input in ways(&*pool) {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!((quoted.fee_mint, quoted.fee_amount), (input, 0), "{what}");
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
                    // Withdrawals that wait, and amounts with no price. The
                    // program takes shares worth nothing, and pays nothing.
                    Err(Refusal::NoDepth | Refusal::Unsupported(_)) => {
                        match run(&mut fresh.clone(), &*pool, &input, amount) {
                            Err(why) => println!("{what}: refused by both: {why}"),
                            Ok(ran) => {
                                let received = ran.outcome.token_delta(&ran.leg.destination);
                                assert_eq!(received, 0, "{what}: the program ran it");
                            }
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

/// **The program pays the wallet that signs**, both ways: a leg for
/// another wallet is declined, and the same trade with its destination
/// moved to that wallet's account is refused by the program.
#[test]
fn a_leg_for_another_wallet_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in ways(&*pool) {
            let what = format!("{name}: {input} for another wallet");
            assert!(!MODULE.info().pays_another_wallet(&pair, &input), "{what}");
            let mut bench = fresh.clone();
            let amount = 1_000_000;
            let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            let pays = quoted.amount;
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
    assert_eq!(refused, OTHER_WALLET, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's, who has the lamports it had. The
/// account the program opens of a lender is the payer's too.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for input in ways(&*pool) {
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
    assert_eq!(ran_all, OTHER_PAYER, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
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

/// The withdrawal or deposit of `amount`, run.
fn run(bench: &mut Bench, pool: &dyn Pool, input: &Address, amount: u64) -> Result<Ran, String> {
    let req = request(bench, pool, input, amount, 1, Mode::ExactIn);
    swap(bench, pool, &req)
        .unwrap_or_else(|decline| panic!("{amount} of {input}: {decline}"))
        .ran()
}

/// **What a vault holds idle is the most it pays, to the last atom**: the
/// largest withdrawal the module prices is paid its quote, and one of a
/// share atom more that pays an atom more is refused by both.
#[test]
fn a_vault_pays_what_it_holds_idle_and_no_more() {
    let mut held = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let input = pool.pair().base.mint;
        let ask = |amount| {
            quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .map(|quoted| quoted.amount)
        };
        if let Err(Refusal::Unsupported(_)) = ask(1_000_000_000) {
            let ran = run(&mut fresh.clone(), &*pool, &input, 1_000_000_000);
            assert!(ran.is_err(), "{name}: a withdrawal that waits ran");
            continue;
        }
        let (mut most, mut over) = (1_000_000, u64::MAX);
        while over - most > 1 {
            let middle = most + (over - most) / 2;
            if ask(middle).is_ok() {
                most = middle;
            } else {
                over = middle;
            }
        }
        let ran = run(&mut fresh.clone(), &*pool, &input, most)
            .unwrap_or_else(|why| panic!("{name}: {most}: {why}"));
        let received = ran.outcome.token_delta(&ran.leg.destination);
        assert_eq!(Ok(received), ask(most).map(i128::from), "{name}");
        let state = Vault::decode(&case.accounts[&pool_of(&case)].data).unwrap();
        let idle = &case.accounts[&state.idle];
        let idle = dad_token::account::decode(&idle.data, &idle.owner)
            .unwrap()
            .amount;
        let supply = dad_token::mint::supply(&case.accounts[&input].data).unwrap();
        println!("{name}: {most} of {supply} shares take {received} of {idle}");
        if most < supply {
            assert_eq!(received, i128::from(idle), "{name}");
            let ran = run(&mut fresh.clone(), &*pool, &input, over);
            assert!(ran.is_err(), "{name}: {over} ran");
        }
        held += 1;
    }
    assert_eq!(held, VAULTS_THAT_PAY, "vaults that pay at once");
}

/// **The rate moves with the clock as the program moves it**: a second, an
/// hour, a day and a year after the case a swap each way pays its quote to
/// the atom, the yearly fee owed and the profit given out.
#[test]
fn a_later_swap_pays_the_rate_of_its_second() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for seconds in [0, 1, 3_600, 86_400, 365 * 86_400] {
            let mut later = fresh.clone();
            later.advance(seconds);
            for (input, amount) in [
                (pool.pair().quote.mint, 100_000_007),
                (pool.pair().base.mint, 1_000_000_007),
            ] {
                let what = format!("{name}: {amount} of {input}, {seconds} s later");
                let pays = quote(&later, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
                let ran = run(&mut later.clone(), &*pool, &input, amount);
                let Ok(quoted) = pays else {
                    assert!(ran.is_err(), "{what}: {pays:?}");
                    refused += 1;
                    continue;
                };
                let ran = ran.unwrap_or_else(|why| panic!("{what}: {why}"));
                let received = ran.outcome.token_delta(&ran.leg.destination);
                assert_eq!(received, i128::from(quoted.amount), "{what}");
                ran_all += 1;
            }
        }
    }
    println!("COUNT later {ran_all}, refused {refused}");
    assert_eq!((ran_all, refused), LATER, "swaps after the case");
}

/// **What its admin or the program's stops is refused by both**, each way
/// on its own: the swap built while it was open does not run.
#[test]
fn a_stopped_way_is_refused_by_both() {
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        // The bit of the vault's own field that stops a way, and of the
        // program's that leaves it open.
        for (stops, lets, stopped) in [(1u8, 2u8, true), (2, 4, false)] {
            for by_the_vault in [true, false] {
                let mut bench = fresh.clone();
                let of = if by_the_vault { key } else { program::PROTOCOL };
                let mut account = bench.account(&of).unwrap();
                if by_the_vault {
                    account.data[464] |= stops;
                } else {
                    account.data[40] &= !lets;
                }
                bench.svm.set_account(of, account).unwrap();
                let pool = open(&bench, &case);
                let input = if stopped {
                    pool.pair().quote.mint
                } else {
                    pool.pair().base.mint
                };
                let answer = quote(
                    &bench,
                    &*pool,
                    &input,
                    1_000_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST,
                );
                assert!(
                    matches!(answer, Err(Refusal::Inactive(_))),
                    "{name}: {answer:?}"
                );
                let ran = run(&mut bench, &*pool, &input, 1_000_000_000);
                assert!(ran.is_err(), "{name}: {input}: the program ran it");
            }
        }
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
    let (_, case, _) = recorded("voltr-usdc").remove(0);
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
