//! Saros's token-swap deploy run on recorded mainnet accounts.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_an_error_of, names, one_atom_short, quote, recorded, request, swap, unaccounted,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Mode, Pool, Query, Refusal, Role, Venue, Walk};
use dad_venue_saros::{SwapPool, MODULE, PROGRAM};

const CASES: &str = "saros-";

/// The cases whose pool opens and is not quoted: no reserves, or a curve
/// other than constant product.
const UNPRICED: [&str; 1] = ["saros-constant-price"];

/// The program's own error for an output under its minimum: 17 in this
/// build, one past SPL's `SwapError::ExceededSlippage` (16), as the
/// program runs it on a minimum one atom over what it pays.
const EXCEEDED_SLIPPAGE: u32 = 17;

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

fn priced_cases() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(name, _, _)| !UNPRICED.contains(&name.as_str()))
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

/// What the program takes for `amount` of `input`, as the module prices
/// it: the amount, or less where the curve keeps less.
fn takes(bench: &Bench, case: &Case, input: &Address, amount: u64) -> u64 {
    let pool = SwapPool::at(MODULE, pool_of(case), &bench.chain()).unwrap();
    let clock = bench.clock();
    pool.priced(&Query {
        accounts: &bench.chain(),
        clock: &clock,
        input: *input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
    .unwrap()
    .takes
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in priced_cases() {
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
    assert_eq!((read, named), (24, 1_088), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the destination receives the quote, the
/// source loses what the module says the program takes, and the same swap
/// asked for one atom more is refused by the program for its limit. Where
/// the module has no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut kept_back, mut unsupported) = (0, 0, 0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    // The swaps that burnt more than a fifth under what their leg
    // declares: none.
    let mut short = Vec::new();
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
                        one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let taken = takes(&fresh, &case, &input, amount);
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
                            (i128::from(taken), i128::from(quoted.amount)),
                            "{what}: paid and received"
                        );
                        kept_back += u32::from(taken < amount);
                        let units = ran.leg_units();
                        if u64::from(ran.leg.compute_units) * 5 < units * 6 {
                            short.push(format!(
                                "{what}: burnt {units} of the {} declared",
                                ran.leg.compute_units
                            ));
                        }
                        least = least.min(units);
                        most = most.max(units);
                        println!("{what}: {} out, burnt {units}", quoted.amount);
                        // The row `venues/saros/tests/data/swaps.in` keeps.
                        println!(
                            "ROW {name} {} {amount} {} {} {taken}",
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
                    Err(Refusal::Unsupported(why)) => {
                        assert!(UNPRICED.contains(&name.as_str()), "{what}: {why}");
                        unsupported += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("a swap burnt {least} to {most} compute units");
    assert_eq!(short, Vec::<String>::new(), "swaps with no fifth of margin");
    assert_eq!(
        (ran_all, refused, kept_back, unsupported),
        (41, 15, 23, 14),
        "swaps to the atom, refused by both, swaps the program took less of, not quoted"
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
    assert_eq!(paid_all, 8, "legs for another wallet");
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
    assert_eq!(ran_all, 8, "swaps another wallet paid for");
}
