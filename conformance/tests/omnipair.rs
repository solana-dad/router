//! Omnipair's program run on recorded mainnet accounts.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_an_error_of, is_the_venues, names, one_atom_short, quote, recorded, request, swap,
    unaccounted,
};
use dad_conformance::{Bench, Case};
use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_omnipair::accounts::PairState;
use dad_venue_omnipair::{program, trade};
use dad_venue_omnipair::{MODULE, PROGRAM};

const CASES: &str = "omnipair-";

/// The program's own error for less than the minimum
/// (`SlippageExceeded`).
const SLIPPAGE_EXCEEDED: u32 = 6018;

/// Anchor's error for a token account that is not the wallet's
/// (`ConstraintTokenOwner`).
const CONSTRAINT_TOKEN_OWNER: u32 = 2015;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 7] = [
    1,
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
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
    assert_eq!((read, named), (28, 2352), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the destination receives the quote, the
/// source loses what the module says the program takes, and the same swap
/// asked for one atom more is refused by the program for its minimum. Where
/// the module has no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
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
                        one_atom_short(&bench, &*pool, &req, SLIPPAGE_EXCEEDED)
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
                        assert!(
                            units <= u64::from(ran.leg.compute_units),
                            "{what}: past its number"
                        );
                        least = least.min(units);
                        most = most.max(units);
                        println!("{what}: {} out, burnt {units}", quoted.amount);
                        // The row `venues/omnipair/tests/data/swaps.in` keeps.
                        println!(
                            "ROW {name} {} {amount} {} {} {amount}",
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
                            is_an_error_of(&why, &PROGRAM),
                            "{what}: not the program's own refusal: {why}"
                        );
                        println!("{what}: refused by both ({why})");
                        println!("ROW {name} {} {amount} no_depth", input == pair.base.mint);
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("a swap burnt {least} to {most} compute units");
    assert_eq!(
        (least, most),
        (81_008, 86_865),
        "recorded swap compute range"
    );
    assert_eq!(
        (ran_all, refused),
        (70, 28),
        "swaps to the atom, refused by both"
    );
}

/// The first amount of the ladder the pool prices for `input` from a
/// million atoms up, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER[2..].iter().find_map(|amount| {
        quote(bench, pool, input, *amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (*amount, quoted.amount))
    })
}

/// **A leg for another wallet is declined, and the program pays only its
/// signer**: the same leg into another wallet's token account is refused
/// by the program; and what the descriptor says of the venue holds.
#[test]
fn the_program_pays_only_the_wallet_that_signs() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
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
            leg.swap.accounts[trade::DESTINATION_AT].pubkey = account;
            let why = bench.run(&leg).unwrap_err();
            assert!(
                is_the_venues(&why, &PROGRAM, CONSTRAINT_TOKEN_OWNER),
                "{what}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!(refused, 14, "legs into another wallet's account");
}

/// Sets the bench's clock `slots` past the case's.
fn later(bench: &mut Bench, case: &Case, slots: u64) {
    let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
    clock.slot = case.slot + slots;
    bench.svm.set_sysvar(&clock);
}

/// Writes `words` over the account at `key`, each at its place.
fn write(bench: &mut Bench, key: Address, words: &[(usize, u64)]) {
    let mut account = bench.svm.get_account(&key).unwrap();
    for (at, word) in words {
        account.data[*at..*at + 8].copy_from_slice(&word.to_le_bytes());
    }
    bench.svm.set_account(key, account).unwrap();
}

/// Swaps on `bench` as it stands, each way, held to the quote: how many
/// paid it to the atom, and how many both sides refused.
fn each_way(bench: &Bench, case: &Case, what: &str, amounts: &[u64]) -> (u32, u32) {
    let pool = open(bench, case);
    let pair = pool.pair();
    let (mut ran, mut refused) = (0, 0);
    for input in [pair.quote.mint, pair.base.mint] {
        for amount in amounts {
            let what = format!("{what}: {amount} of {input}");
            let quoted = quote(bench, &*pool, &input, *amount, Mode::ExactIn, Walk::WIDEST);
            let asked = quoted.as_ref().map_or(1, |quoted| quoted.amount);
            let mut bench = bench.clone();
            let req = request(&bench, &*pool, &input, *amount, asked, Mode::ExactIn);
            let sent = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            match quoted {
                Ok(_) => {
                    let swapped = sent
                        .ran()
                        .unwrap_or_else(|why| panic!("{what}: quoted {asked}: {why}"));
                    assert_eq!(
                        swapped.outcome.token_delta(&swapped.leg.destination),
                        i128::from(asked),
                        "{what}"
                    );
                    let burnt = swapped.leg_units();
                    println!("{what}: burnt {burnt}");
                    assert!(
                        burnt <= u64::from(swapped.leg.compute_units),
                        "{what}: {burnt}"
                    );
                    ran += 1;
                }
                Err(refusal) => {
                    let why = sent
                        .outcome
                        .err()
                        .unwrap_or_else(|| panic!("{what}: {refusal}, and the program ran"));
                    match refusal {
                        Refusal::NoDepth => {
                            assert!(is_an_error_of(&why, &PROGRAM), "{what}: {why}");
                        }
                        // Interest past a u64: the program panics.
                        Refusal::Degenerate(_) => {
                            assert!(why.contains("ProgramFailedToComplete"), "{what}: {why}");
                        }
                        other => panic!("{what}: {other}"),
                    }
                    refused += 1;
                }
            }
        }
    }
    (ran, refused)
}

/// **A quote is the program's at the slot it is asked for**: from the
/// next one to two years on, with whatever the borrowers owe by then.
#[test]
fn a_quote_follows_the_interest_to_the_clocks_slot() {
    let (mut ran, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for slots in [1, 2, 150, 9_000, 216_000, 6_480_000, 157_680_000] {
            let mut bench = fresh.clone();
            later(&mut bench, &case, slots);
            let what = format!("{name}, {slots} slots on");
            let (paid, both) = each_way(&bench, &case, &what, &[10_000_000, 1_000_000_000]);
            ran += paid;
            refused += both;
        }
    }
    assert_eq!(
        (ran, refused),
        (180, 16),
        "swaps to the atom, refused by both"
    );
}

/// **The interest is the program's on every branch of its model**: a pair
/// lent by a tenth, two fifths, nine tenths and all of its reserves, under
/// models slow and fast, with a floor and a cap or none, the rate under,
/// between and over them, from a slot to months after the last update.
#[test]
fn the_interest_is_the_programs_on_every_branch_of_its_model() {
    const RESERVE: u64 = 9_000_000_000_000;
    let (name, case, fresh) = recorded(CASES)
        .into_iter()
        .find(|(name, _, _)| name == "omnipair-meta-usdc")
        .unwrap();
    let pair = pool_of(&case);
    let state = PairState::decode(&fresh.account(&pair).unwrap().data).unwrap();
    // A pair of no collateral factor keeps its numbers from here on.
    let at = 147;
    let (mut ran, mut refused) = (0, 0);
    for (speed, least, most) in [
        (2, 10_000_000, 0),
        (8, 0, 0),
        (192, 10_000_000, 80_000_000),
        (192, 50_000_000, 10_000_000_000),
    ] {
        for lent in [RESERVE / 10, RESERVE / 5 * 2, RESERVE / 10 * 9, RESERVE] {
            for rate in [1_000_000, 60_000_000, 20_000_000_000] {
                for slots in [1, 700, 60_000, 4_000_000, 30_000_000] {
                    let mut bench = fresh.clone();
                    write(
                        &mut bench,
                        state.rate_model,
                        &[
                            (8, speed),
                            (16, 300_000_000),
                            (24, 500_000_000),
                            (40, least),
                            (48, most),
                        ],
                    );
                    write(
                        &mut bench,
                        pair,
                        &[
                            (at, RESERVE),
                            (at + 8, RESERVE / 3),
                            (at + 16, RESERVE - lent),
                            (at + 24, RESERVE / 3 - lent / 3),
                            (at + 64, case.slot),
                            (at + 72, rate),
                            (at + 80, rate / 7),
                            (at + 88, lent),
                            (at + 96, lent / 3),
                        ],
                    );
                    for (mint, bump) in [
                        (state.token_0.mint, state.token_0.vault_bump),
                        (state.token_1.mint, state.token_1.vault_bump),
                    ] {
                        let vault = program::vault(&pair, &mint, bump).unwrap();
                        write(&mut bench, vault, &[(64, RESERVE)]);
                    }
                    later(&mut bench, &case, slots);
                    let what = format!(
                        "{name}: speed {speed}, {least} to {most}, lent {lent}, at {rate}, {slots} \
                         slots on"
                    );
                    let (paid, both) =
                        each_way(&bench, &case, &what, &[1_000_000, 700_000_000_000]);
                    ran += paid;
                    refused += both;
                }
            }
        }
    }
    assert_eq!(
        (ran, refused),
        (616, 344),
        "swaps to the atom, refused by both"
    );
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing: the
/// leg declares no rent, and the trader has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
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
    assert_eq!(ran_all, 14, "swaps another wallet paid for");
}
