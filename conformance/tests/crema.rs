//! **Crema, proved on the recorded pools.**
//!
//! Each recorded pool is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison. Both directions, exact-in and
//! exact-out, at every size, on pools of every tick spacing in use. Where
//! the module has no number, the program refuses.

use std::sync::Arc;

use dad_conformance::bench::wallet;
use dad_conformance::proof::{
    holds, is_an_error_of, is_the_venues, names, one_atom_short, quote, recorded, request, swap,
    unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_crema::program::{self, PROGRAM};
use dad_venue_crema::{trade, MODULE};

const CASES: &str = "crema-";

/// What the program fails a swap with when it pays less than the least
/// output asked.
const TOO_LITTLE_PAID: u32 = 6_040;
/// What it fails a swap with when it takes more than the most input asked.
const TOO_MUCH_TAKEN: u32 = 6_039;

/// What it fails a swap with that names a token account of another wallet.
const NOT_THE_TRADERS: u32 = 6_017;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(7);

/// The amounts a pair is asked for, each way.
const LADDER: [u64; 12] = [
    1,
    1_000,
    10_000,
    100_000,
    1_000_000,
    3_000_000,
    10_000_000,
    30_000_000,
    100_000_000,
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
    open_at(bench, pool_of(case))
}

fn open_at(bench: &Bench, key: Address) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The first amount of the ladder from a thousand atoms the pool prices
/// for `input`, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER[1..].iter().find_map(|amount| {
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
    assert_eq!((read, named), (57, 2_088), "accounts read, accounts named");
}

/// **Each swap of `amount` of `input` in `mode`, run at its quote**: one
/// atom past the quote the program refuses, at the quote it pays it to the
/// atom, and its compute is declared with a fifth of margin. Where the
/// module has no number, the program refuses. `true` for a swap run.
#[allow(clippy::too_many_arguments)]
fn held_at_its_quote(
    what: &str,
    case: &Case,
    fresh: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
    short: &mut Vec<String>,
) -> bool {
    match quote(fresh, pool, input, amount, mode, Walk::WIDEST) {
        Ok(quoted) => {
            assert_eq!(quoted.fee_mint, *input, "{what}");
            let mut bench = fresh.clone();
            let (amount_in, amount_out, code) = match mode {
                Mode::ExactIn => (amount, quoted.amount, TOO_LITTLE_PAID),
                Mode::ExactOut => (quoted.amount, amount, TOO_MUCH_TAKEN),
            };
            let mut req = request(&bench, pool, input, amount_in, amount_out, mode);
            req.walk_steps = quoted.walk_steps;
            one_atom_short(&bench, pool, &req, code)
                .unwrap_or_else(|why| panic!("{what}: an atom past the quote: {why}"));
            let ran = swap(&mut bench, pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
            holds(&bench, case, pool, &req, &ran, (amount_in, amount_out))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let received = ran.outcome.token_delta(&ran.leg.destination);
            let paid = -ran.outcome.token_delta(&ran.leg.source);
            assert_eq!(
                (paid, received),
                (i128::from(amount_in), i128::from(amount_out)),
                "{what}: paid and received"
            );
            let units = ran.leg_units();
            if u64::from(ran.leg.compute_units) * 5 < units * 6 {
                short.push(format!(
                    "{what}: {} turns burnt {units} of the {} declared",
                    quoted.walk_steps.unwrap_or(0),
                    ran.leg.compute_units
                ));
            }
            true
        }
        Err(Refusal::NoDepth) => {
            let mut bench = fresh.clone();
            let req = match mode {
                Mode::ExactIn => request(&bench, pool, input, amount, 1, Mode::ExactIn),
                Mode::ExactOut => request(&bench, pool, input, 1 << 60, amount, Mode::ExactOut),
            };
            let why = swap(&mut bench, pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .outcome
                .err()
                .unwrap_or_else(|| panic!("{what}: the module refuses and the program ran"));
            assert!(
                is_an_error_of(&why, &program::PROGRAM)
                    || why.contains(&format!("Program {} failed", program::PROGRAM)),
                "{what}: not the program's own refusal: {why}"
            );
            false
        }
        Err(other) => panic!("{what}: {other}"),
    }
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool, with the input pinned and with the output
/// pinned. Where the module has no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = ([0; 2], [0; 2]);
    let mut short: Vec<String> = Vec::new();
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for (m, mode) in [Mode::ExactIn, Mode::ExactOut].into_iter().enumerate() {
                for amount in LADDER {
                    let what = format!("{name}: {amount} of {input}, {mode:?}");
                    if held_at_its_quote(
                        &what, &case, &fresh, &*pool, &input, amount, mode, &mut short,
                    ) {
                        ran_all[m] += 1;
                    } else {
                        refused[m] += 1;
                    }
                }
            }
        }
    }
    assert_eq!(short, Vec::<String>::new(), "swaps with no fifth of margin");
    assert_eq!(
        (ran_all, refused),
        ([101, 107], [43, 37]),
        "swaps to the atom, refused: exact-in, exact-out"
    );
}

/// **A leg for another wallet is declined, and the program pays only its
/// signer**: the same leg into another wallet's token account is refused
/// by the program; and what the descriptor says of the venue holds.
#[test]
fn the_program_pays_only_the_wallet_that_signs() {
    let mut refused = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, output) in [
            (pair.quote.mint, pair.base.mint),
            (pair.base.mint, pair.quote.mint),
        ] {
            let what = format!("{name}: {input} for another wallet");
            assert!(!MODULE.info().pays_another_wallet(&pair, &input), "{what}");
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            let (chain, clock) = (fresh.chain(), fresh.clock());
            check::descriptor(&MODULE, &*pool, &req, &ANOTHER, &chain, &clock)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let theirs = LegReq {
                recipient: ANOTHER,
                ..req
            };
            assert!(
                matches!(
                    pool.leg(&theirs, &chain, &clock),
                    Err(Decline::Recipient(_))
                ),
                "{what}"
            );
            let account = bench.fund(&ANOTHER, &output, &TOKEN_PROGRAM, 0).unwrap();
            let trader = bench.trader;
            bench.fund(&trader, &input, &TOKEN_PROGRAM, amount).unwrap();
            let mut leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            let base_in = input == pair.base.mint;
            leg.swap.accounts[if base_in {
                trade::USER_B_AT
            } else {
                trade::USER_A_AT
            }]
            .pubkey = account;
            let why = bench.run(&leg).unwrap_err();
            assert!(
                is_the_venues(&why, &PROGRAM, NOT_THE_TRADERS),
                "{what}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!(refused, 11, "legs into another wallet's account");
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
    assert_eq!(ran_all, 11, "swaps another wallet paid for");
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
    assert_eq!(ran_all, 10, "legs run with another input");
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
    assert_eq!(images, 24, "images held to the chain's");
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
    assert_eq!(held, 6, "cases held");
}
