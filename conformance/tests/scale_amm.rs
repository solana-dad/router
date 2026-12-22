//! Scale's AMM run on recorded mainnet accounts.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_an_error_of, is_the_venues, names, one_atom_short, programs_dir, quote, recorded,
    request, swap, unaccounted,
};
use dad_conformance::{Bench, Case};
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_scale_amm::accounts::{PlatformConfig, BENEFICIARIES};
use dad_venue_scale_amm::program::CONFIG;
use dad_venue_scale_amm::{trade, MODULE, PROGRAM};

const CASES: &str = "scale-amm-";

/// The program's own error for less than the minimum
/// (`InsufficientOutput`).
const INSUFFICIENT_OUTPUT: u32 = 6010;

/// The program's own error for a token account of another wallet.
const NOT_THE_TRADERS: u32 = 6005;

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
    assert_eq!((read, named), (28, 1_744), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the destination receives the quote, the
/// source loses what the module says the program takes, and the same swap
/// asked for one atom more is refused by the program for its minimum. Where
/// the module has no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut inactive) = (0, 0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!(quoted.fee_mint, pair.quote.mint, "{what}");
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        one_atom_short(&bench, &*pool, &req, INSUFFICIENT_OUTPUT)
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
                        println!(
                            "{what}: {} out, burnt {units} of {}",
                            quoted.amount, ran.leg.compute_units
                        );
                        // The row `venues/scale-amm/tests/data/swaps.in` keeps.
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
                    Err(Refusal::Inactive(why)) => {
                        assert!(
                            ["scale-amm-no-fee-account", "scale-amm-unsold"]
                                .contains(&name.as_str()),
                            "{what}: {why}"
                        );
                        let mut bench = fresh.clone();
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .outcome
                            .err()
                            .unwrap_or_else(|| panic!("{what}: inactive, and the program ran"));
                        println!("{what}: inactive, refused by the program ({why})");
                        inactive += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("a swap burnt {least} to {most} compute units");
    assert_eq!(
        (least, most),
        (37_675, 58_549),
        "recorded swap compute range"
    );
    assert_eq!(
        (ran_all, refused, inactive),
        (38, 4, 28),
        "swaps to the atom, refused by both, inactive"
    );
}

/// **A pool of any number of beneficiaries pays its quote and burns what
/// its leg declares, with a fifth of margin**: each case's pool, given
/// from none to the five the account has room for.
#[test]
fn every_number_of_beneficiaries_is_quoted_to_the_atom() {
    let mut ran_all = 0;
    let mut short = Vec::new();
    for (name, recorded, _) in recorded(CASES) {
        if ["scale-amm-no-fee-account", "scale-amm-unsold"].contains(&name.as_str()) {
            continue;
        }
        let key = pool_of(&recorded);
        // Every beneficiary is the platform: its token account is there.
        let config = &recorded.accounts[&CONFIG].data;
        let platform = PlatformConfig::decode(config).unwrap().platform.wallet;
        for count in 0..=BENEFICIARIES {
            let mut case = recorded.clone();
            let pool = case.accounts.get_mut(&key).unwrap();
            pool.data[154] = count as u8;
            for i in 0..count {
                let at = 155 + 34 * i;
                pool.data[at..at + 32].copy_from_slice(platform.as_ref());
                pool.data[at + 32..at + 34].copy_from_slice(&(33 + i as u16).to_le_bytes());
            }
            let fresh = Bench::new(&case, &programs_dir()).unwrap();
            let pool = open(&fresh, &case);
            let pair = pool.pair();
            for input in [pair.quote.mint, pair.base.mint] {
                let what = format!("{name}: {count} beneficiaries, {input}");
                let amount = 1_234_567_891;
                let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                let mut bench = fresh.clone();
                let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                one_atom_short(&bench, &*pool, &req, INSUFFICIENT_OUTPUT)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(quoted.amount),
                    "{what}"
                );
                let units = ran.leg_units();
                println!("{what}: burnt {units} of {}", ran.leg.compute_units);
                if u64::from(ran.leg.compute_units) * 5 < units * 6 {
                    short.push(format!(
                        "{what}: burnt {units} of the {} declared",
                        ran.leg.compute_units
                    ));
                }
                ran_all += 1;
            }
        }
    }
    assert_eq!(short, Vec::<String>::new(), "swaps with no fifth of margin");
    assert_eq!(ran_all, 36, "swaps to the atom");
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
        for (gives, receives) in [(pair.quote, pair.base), (pair.base, pair.quote)] {
            let input = gives.mint;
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
            let account = bench
                .fund(&ANOTHER, &receives.mint, &receives.token_program, 0)
                .unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &gives.token_program, amount)
                .unwrap();
            let mut leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            let base_in = input == pair.base.mint;
            leg.swap.accounts[if base_in {
                trade::TRADER_A_AT
            } else {
                trade::TRADER_B_AT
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
    assert_eq!(refused, 6, "legs into another wallet's account");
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
