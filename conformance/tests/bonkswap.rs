//! Bonkswap's program run on recorded mainnet accounts.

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
use dad_venue_bonkswap::trade;
use dad_venue_bonkswap::{MODULE, PROGRAM};

const CASES: &str = "bonkswap-";

/// The program's own error for a price past the limit
/// (`PriceLimitExceeded`).
const PRICE_LIMIT_EXCEEDED: u32 = 6009;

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
    assert_eq!((read, named), (0, 1536), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the destination receives the quote, the
/// source loses what the module says the program takes, and the same swap
/// asked for one atom more is refused by the program for its limit. Where
/// the module has no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    // The furthest a swap burnt under what its leg declares.
    let mut furthest = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        let output = if input == pair.base.mint {
                            pair.quote.mint
                        } else {
                            pair.base.mint
                        };
                        assert_eq!(quoted.fee_mint, output, "{what}");
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        one_atom_short(&bench, &*pool, &req, PRICE_LIMIT_EXCEEDED)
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
                        // The number is a model of the burn, tries counted.
                        let over = u64::from(ran.leg.compute_units).checked_sub(units);
                        let over = over.unwrap_or_else(|| panic!("{what}: past its number"));
                        furthest = furthest.max(over);
                        least = least.min(units);
                        most = most.max(units);
                        println!("{what}: {} out, burnt {units}", quoted.amount);
                        // The row `venues/bonkswap/tests/data/swaps.in` keeps.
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
                        // A swap that leaves the pool less than an atom
                        // fails the program with no error of its own.
                        assert!(
                            is_an_error_of(&why, &PROGRAM)
                                || why.contains("ProgramFailedToComplete"),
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
    assert!(furthest <= 3_700, "{furthest} units under a leg's number");
    assert_eq!(
        (ran_all, refused),
        (37, 19),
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
        for (input, output, paid_at) in [
            (pair.quote.mint, pair.base.mint, trade::TRADER_X_AT),
            (pair.base.mint, pair.quote.mint, trade::TRADER_Y_AT),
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
            leg.swap.accounts[paid_at].pubkey = account;
            let why = bench.run(&leg).unwrap_err();
            assert!(
                is_the_venues(&why, &PROGRAM, CONSTRAINT_TOKEN_OWNER),
                "{what}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!(refused, 6, "legs into another wallet's account");
}

/// **A leg's price limit holds its minimum as trades move the pool**: a
/// leg built at a slippage, sent after another swap the same way, runs
/// where the pool moved still pays the minimum and is refused for its
/// limit where it does not. The two disagree by no more than a unit of
/// the program's price, a part in 10⁶ of what is paid on these pools.
#[test]
fn a_price_limit_holds_the_minimum_on_a_pool_that_moved() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let key = pool_of(&case);
        let pair = pool.pair();
        let state = fresh.account(&key).unwrap();
        let state = dad_venue_bonkswap::accounts::PoolState::decode(&state.data).unwrap();
        for (input, reserve) in [
            (pair.base.mint, state.reserve_x),
            (pair.quote.mint, state.reserve_y),
        ] {
            for (share, bps) in [(1_000, 50), (1_000, 300), (20, 100), (3, 100)] {
                let amount = reserve / share;
                let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let req = LegReq {
                    slippage_bps: bps,
                    ..request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn)
                };
                let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                let minimum = i128::from(req.min_out());
                for before in [4_000u64, 1_000, 401, 399, 200, 134, 100, 66, 60, 40, 10] {
                    let what = format!("{name}: {amount} of {input} at {bps}, 1/{before} before");
                    let mut bench = fresh.clone();
                    let first = request(&bench, &*pool, &input, reserve / before, 1, Mode::ExactIn);
                    swap(&mut bench, &*pool, &first)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                        .ran()
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    let trader = bench.trader;
                    bench.fund(&trader, &input, &TOKEN_PROGRAM, amount).unwrap();
                    let moved = open(&bench, &case);
                    let pays = quote(&bench, &*moved, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .map_or(0, |quoted| i128::from(quoted.amount));
                    let slack = minimum / 1_000_000 + 2;
                    match bench.run(&leg) {
                        Ok(outcome) => {
                            let paid = outcome.token_delta(&leg.destination);
                            assert_eq!(paid, pays, "{what}");
                            assert!(paid + slack >= minimum, "{what}: {paid} under {minimum}");
                            ran_all += 1;
                        }
                        Err(why) => {
                            assert!(
                                is_the_venues(&why, &PROGRAM, PRICE_LIMIT_EXCEEDED),
                                "{what}: {why}"
                            );
                            assert!(pays <= minimum + slack, "{what}: {pays} over {minimum}");
                            refused += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        (ran_all, refused),
        (132, 132),
        "legs that ran, legs stopped"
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
    assert_eq!(ran_all, 6, "swaps another wallet paid for");
}
