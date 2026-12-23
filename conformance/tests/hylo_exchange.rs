//! **The Hylo Exchange module against Hylo's program.**
//!
//! Every pair of six accounts: two of cbBTC's, ZEC's, HYPE's and ONyc's
//! each, the two of staked SOL, and USDC's. The module quotes, builds, and
//! the program runs what it built with a slippage of zero: a quote one atom
//! above what it pays reverts, one atom below fails the comparison. Then the
//! same at every price that changes what the program lets through and what
//! it charges, and at the edge of what an epoch trades.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::pairs::held_by;
use dad_conformance::proof::{
    holds, names, one_atom_short, quote, recorded, request, swap, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::{check, Address, Decline, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_hylo_exchange::accounts::{Hylo, Pair, Price};
use dad_venue_hylo_exchange::program::{usdc, HYLO, PRICES, PROGRAM, USDC_PAIR};
use dad_venue_hylo_exchange::{MODULE, PRICE_ENDS};

// COUNTS

const READ_NAMED: (usize, usize) = (86, 4000);
const RAN_REFUSED: (usize, usize) = (83, 137);
const ANOTHER_WALLET: usize = 16;
const ANOTHER_PAYER: usize = 13;
const WRITTEN: (usize, usize) = (12, 10);
const PRICED: (usize, usize) = (507, 509);
const LIMITED: usize = 24;
const IMAGES: usize = 24;
/// The byte of a price that says when it was made, and how long ago.
const LAST_SECOND: [(usize, u64); 3] = [(93, 3), (93, 10), (93, 60)];

const CASES: &str = "hylo-exchange-";

/// The program's own error for an output under its minimum.
const EXCEEDED_SLIPPAGE: u32 = 13_026;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pair is asked for, each way: from an atom to more than
/// the venue holds of any token.
const LADDER: [u64; 10] = [
    1,
    2,
    7,
    1_000,
    1_234_567,
    50_000_000,
    1_000_000_000,
    40_000_000_000,
    3_000_000_000_000,
    1_000_000_000_000_000,
];

/// The pools of a case, opened from the bench as it is now: every pair of
/// the program's accounts whose two mints it holds.
fn pools(bench: &Bench, case: &Case) -> Vec<Arc<dyn Pool>> {
    let accounts = case.accounts.iter();
    let all: Vec<Arc<dyn Pool>> = accounts
        .filter(|(_, account)| account.owner == PROGRAM)
        .filter(|(_, account)| MODULE.names(Role::Pool, &account.data).is_some())
        .flat_map(|(key, _)| held_by(&MODULE, case, key))
        .map(|candidate| {
            MODULE
                .open(&candidate, &bench.chain())
                .unwrap_or_else(|refusal| panic!("{candidate:?}: {refusal}"))
        })
        .collect();
    assert!(!all.is_empty(), "a case with no pair");
    all
}

/// **The recorded cases, a second before**: one was recorded in the last
/// second the program takes its price for hyUSD, where the module gives none.
fn before() -> Vec<(String, Case, Bench)> {
    let mut all = recorded(CASES);
    for (_, _, bench) in &mut all {
        let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
        clock.unix_timestamp -= 1;
        bench.svm.set_sysvar(&clock);
    }
    all
}

/// Every way of every pair of a case.
fn ways(bench: &Bench, case: &Case) -> Vec<(Arc<dyn Pool>, Address)> {
    let of = |pool: Arc<dyn Pool>| {
        let pair = pool.pair();
        [pair.quote.mint, pair.base.mint].map(|input| (pool.clone(), input))
    };
    pools(bench, case).into_iter().flat_map(of).collect()
}

/// The account at `key` with `bytes` written at `at`.
fn write(bench: &mut Bench, key: Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(&key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(key, account).unwrap();
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for (pool, input) in ways(&fresh, &case) {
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
    for (name, case, fresh) in before() {
        for (pool, input) in ways(&fresh, &case) {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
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
                    Err(Refusal::NoDepth | Refusal::Inactive(_)) => {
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

/// **The program pays the trader alone**: a leg for another wallet is
/// declined, and the same trade with its destination moved to that wallet's
/// account is refused by the program.
#[test]
fn a_leg_for_another_wallet_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let fresh = at_price(&fresh, &case, 10_000);
        for (pool, input) in ways(&fresh, &case) {
            let what = format!("{name}: {input} for another wallet");
            let pair = pool.pair();
            assert!(!MODULE.info().pays_another_wallet(&pair, &input), "{what}");
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let (chain, clock) = (fresh.chain(), fresh.clock());
            let mut req = request(&fresh, &*pool, &input, amount, pays, Mode::ExactIn);
            check::descriptor(&MODULE, &*pool, &req, &ANOTHER, &chain, &clock)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let mut leg = pool.leg(&req, &chain, &clock).unwrap();
            req.recipient = ANOTHER;
            let declined = pool.leg(&req, &chain, &clock);
            assert!(matches!(declined, Err(Decline::Recipient(_))), "{what}");
            let output = pair.other(&input).unwrap();
            let theirs = pda::ata(&ANOTHER, &output.token_program, &output.mint).unwrap();
            for meta in &mut leg.swap.accounts {
                if meta.pubkey == leg.destination {
                    meta.pubkey = theirs;
                }
            }
            leg.destination = theirs;
            leg.token_accounts[1].address = theirs;
            leg.token_accounts[1].owner = ANOTHER;
            let mut bench = fresh.clone();
            let trader = bench.trader;
            bench.fund(&trader, &input, &TOKEN_PROGRAM, amount).unwrap();
            assert!(bench.run(&leg).is_err(), "{what}: the program ran it");
            refused += 1;
        }
    }
    println!("COUNT for another wallet {refused}");
    assert_eq!(refused, ANOTHER_WALLET, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing: the
/// leg declares no rent, and the trader has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in before() {
        for (pool, input) in ways(&fresh, &case) {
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
    assert_eq!(ran_all, ANOTHER_PAYER, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in before() {
        for (pool, input) in ways(&fresh, &case) {
            let (built_for, written) = (10_000_000u64, 3_333_333u64);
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

/// The bench with `part` ten-thousandths of the price Pyth gives, made and
/// posted now: hyUSD is minted on a price of a few seconds alone. The vault of
/// USDC, which holds an atom, is given what it may pay.
fn at_price(fresh: &Bench, case: &Case, part: u64) -> Bench {
    let mut bench = fresh.clone();
    for (key, account) in &case.accounts {
        if Price::decode(&account.data).is_none() {
            continue;
        }
        assert_eq!(account.owner, PRICES);
        let price = u64::from_le_bytes(account.data[73..81].try_into().unwrap());
        write(&mut bench, *key, 73, &(price / 10_000 * part).to_le_bytes());
        let now = bench.clock().unix_timestamp;
        write(&mut bench, *key, 93, &now.to_le_bytes());
        let slot = bench.clock().slot;
        write(&mut bench, *key, 125, &slot.to_le_bytes());
    }
    if case.accounts.contains_key(&usdc::VAULT) {
        let held = 7_000_000_000u64;
        write(&mut bench, usdc::VAULT, 64, &held.to_le_bytes());
    }
    bench
}

/// What the module and the program agree on.
#[derive(Debug, PartialEq, Eq)]
enum Agreed {
    /// A price, to the atom.
    Priced,
    /// No swap.
    Refused,
    /// The program runs the swap, on a price it refuses a second later: the
    /// module leaves the swap that second to land.
    LastSecond,
}

/// **The module and the program agree** on `amount` of `input` as the bench
/// is: what the module quotes is paid to the atom, and one atom more is
/// refused; what it refuses, the program refuses, but in the last second of a
/// price, which the program takes.
fn agree(bench: &Bench, pool: &dyn Pool, input: &Address, amount: u64, what: &str) -> Agreed {
    let answer = quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST);
    let mut bench = bench.clone();
    let pays = match &answer {
        Ok(quoted) => quoted.amount,
        Err(Refusal::NoDepth | Refusal::Inactive(_) | Refusal::Degenerate(_)) => 1,
        Err(other) => panic!("{what}: {other}"),
    };
    let req = request(&bench, pool, input, amount, pays, Mode::ExactIn);
    if answer.is_ok() {
        one_atom_short(&bench, pool, &req, EXCEEDED_SLIPPAGE)
            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    }
    let sent = swap(&mut bench, pool, &req).unwrap_or_else(|decline| panic!("{what}: {decline}"));
    match (answer, sent.ran()) {
        (Ok(quoted), Ok(ran)) => {
            let received = ran.outcome.token_delta(&ran.leg.destination);
            assert_eq!(received, i128::from(quoted.amount), "{what}");
            let (units, declared) = (ran.leg_units(), u64::from(ran.leg.compute_units));
            assert!(declared * 5 >= units * 6, "{what}: burnt {units}");
            Agreed::Priced
        }
        (Err(Refusal::Inactive(PRICE_ENDS)), Ok(_)) => Agreed::LastSecond,
        (Err(_), Err(_)) => Agreed::Refused,
        (Ok(quoted), Err(why)) => panic!("{what}: quoted {}: {why}", quoted.amount),
        (Err(refusal), Ok(_)) => panic!("{what}: the module says {refusal}, the program ran it"),
    }
}

/// The amounts a changed state is asked for.
const SOME: [u64; 4] = [1_000, 1_000_003, 777_777_777, 30_000_000_000];

/// **At every price the module and the program agree**: what backs hyUSD is
/// worth from under it to twice it, so that every fee and every limit of the
/// ratio is met; USDC goes a hundredth either side of a dollar.
#[test]
fn every_price_is_quoted_as_the_program_runs_it() {
    let (mut ran, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let near = case.accounts.contains_key(&USDC_PAIR);
        let parts: &[u64] = match near {
            true => &[9_900, 9_980, 9_995, 10_000, 10_005, 10_020, 10_100],
            false => &[
                4_000, 5_500, 6_200, 6_800, 7_400, 7_900, 8_400, 8_900, 9_400, 10_600, 11_500,
                13_000,
            ],
        };
        for part in parts {
            let bench = at_price(&fresh, &case, *part);
            for (pool, input) in ways(&bench, &case) {
                for amount in SOME {
                    let what = format!("{name}, {part} of the price: {amount} of {input}");
                    match agree(&bench, &*pool, &input, amount, &what) {
                        Agreed::Priced => ran += 1,
                        Agreed::Refused => refused += 1,
                        Agreed::LastSecond => panic!("{what}: a price made now"),
                    }
                }
            }
        }
    }
    println!("COUNT every price: ran {ran}, refused {refused}");
    assert_eq!((ran, refused), PRICED, "swaps to the atom, refused by both");
}

/// Where the account at `key` says what an epoch may mint, what may be
/// redeemed 18 bytes on, and the epoch 54 bytes on.
fn volumes(key: &Address) -> usize {
    match *key {
        HYLO => 499,
        _ => 314,
    }
}

/// **What an epoch trades is limited, and both stop at the same atom**: what
/// a swap adds is read from the account it left; a swap that fills the limit
/// runs, and one with an atom less of room is refused.
#[test]
fn an_epoch_trades_up_to_its_limit() {
    let mut limited = 0;
    for ((name, case, fresh), part) in recorded(CASES)
        .into_iter()
        .flat_map(|of| [10_000, 7_400].map(|part| (of.clone(), part)))
    {
        // At the recorded price hyUSD is minted, at three fourths of it
        // redeemed.
        let fresh = at_price(&fresh, &case, part);
        for (pool, input) in ways(&fresh, &case) {
            let key = pool.key();
            if key == USDC_PAIR {
                continue;
            }
            let Some((amount, _)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let word = |bench: &Bench, at: usize| {
                let data = bench.account(&key).unwrap().data;
                u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
            };
            let mut after = fresh.clone();
            let req = request(&after, &*pool, &input, amount, 1, Mode::ExactIn);
            swap(&mut after, &*pool, &req).unwrap().ran().unwrap();
            for limit in [volumes(&key), volumes(&key) + 18] {
                let traded = limit + 9;
                let before = match word(&fresh, volumes(&key) + 54) < fresh.clock().epoch {
                    true => 0,
                    false => word(&fresh, traded),
                };
                let added = word(&after, traded).checked_sub(before);
                let Some(added) = added.filter(|added| *added != 0) else {
                    continue;
                };
                for (room, runs) in [(added, true), (added - 1, false)] {
                    let mut bench = fresh.clone();
                    let epoch = bench.clock().epoch;
                    write(&mut bench, key, volumes(&key) + 54, &epoch.to_le_bytes());
                    let most = word(&fresh, limit);
                    write(&mut bench, key, traded, &(most - room).to_le_bytes());
                    let what = format!("{name}: {amount} of {input}, room for {room}");
                    let [pool] = &ways(&bench, &case)
                        .into_iter()
                        .filter(|(other, sold)| other.pair() == pool.pair() && *sold == input)
                        .map(|(pool, _)| pool)
                        .collect::<Vec<_>>()[..]
                    else {
                        panic!("{what}: not one pool")
                    };
                    assert_eq!(
                        agree(&bench, &**pool, &input, amount, &what) == Agreed::Priced,
                        runs,
                        "{what}"
                    );
                }
                limited += 1;
            }
        }
    }
    println!("COUNT limited {limited}");
    assert_eq!(limited, LIMITED, "swaps stopped at the epoch's limit");
}

/// **What stops a pair stops both**: the program or the pair paused, a yield
/// not taken this epoch, what staked SOL is worth not read this epoch, hyUSD
/// owed to its stakers, and a price that gets old by the second.
#[test]
fn what_stops_a_pair_stops_both() {
    // How long ago the prices were made that only the program takes.
    let mut last = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        // Which byte of which account is turned.
        let mut turned = vec![(HYLO, 478)];
        for (key, account) in &case.accounts {
            if account.owner != PROGRAM {
                continue;
            }
            let places: &[usize] = match (*key, account.data.len()) {
                (HYLO, _) => &[479, 304, 321, 489],
                (_, Pair::LEN) => &[286, 161, 296],
                (USDC_PAIR, _) => &[45],
                // The header of a staked SOL.
                _ => &[131],
            };
            turned.extend(places.iter().map(|at| (*key, *at)));
        }
        for (key, at) in turned {
            let mut bench = at_price(&fresh, &case, 10_000);
            let byte = bench.account(&key).unwrap().data[at] ^ 1;
            write(&mut bench, key, at, &[byte]);
            let mut runs = 0;
            for (pool, input) in ways(&bench, &case) {
                let what = format!("{name}: {input}, byte {at} of {key}");
                let agreed = agree(&bench, &*pool, &input, 1_000_003, &what);
                assert_ne!(agreed, Agreed::LastSecond, "{what}");
                runs += usize::from(agreed == Agreed::Priced);
            }
            println!("{name}: byte {at} of {key}: {runs} ways run");
        }
        // The second Pyth made the price in, then the slot it was posted in,
        // each side of a fourth of the time one stands, and of all of it.
        let prices = case.accounts.iter().filter(|(_, a)| a.owner == PRICES);
        let oracles: Vec<Address> = prices.map(|(key, _)| *key).collect();
        for (at, ago) in [
            (93, [1, 3, 4, 10, 11, 15, 16, 60, 61]),
            (125, [1, 15, 16, 50, 51, 75, 76, 300, 301]),
        ] {
            for ago in ago {
                let mut bench = at_price(&fresh, &case, 10_000);
                let now = match at {
                    93 => bench.clock().unix_timestamp as u64,
                    _ => bench.clock().slot,
                };
                for oracle in &oracles {
                    write(&mut bench, *oracle, at, &(now - ago).to_le_bytes());
                }
                let mut runs = 0;
                for (pool, input) in ways(&bench, &case) {
                    let what = format!("{name}: {input}, byte {at} says {ago} ago");
                    match agree(&bench, &*pool, &input, 1_000_003, &what) {
                        Agreed::Priced => runs += 1,
                        Agreed::Refused => (),
                        Agreed::LastSecond => last.push((at, ago)),
                    }
                }
                println!("{name}: byte {at} says {ago} ago: {runs} ways run");
            }
        }
    }
    println!("COUNT the last second of a price: {last:?}");
    last.sort_unstable();
    last.dedup();
    assert_eq!(last, LAST_SECOND, "the seconds only the program takes");
}

/// **The module registers beside the others**, and each of the program's
/// accounts is told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_huma::MODULE,
        &dad_venue_sanctum_infinity::MODULE,
    ])
    .unwrap();
    for (name, case, _) in recorded(CASES) {
        for (key, account) in &case.accounts {
            if account.owner != PROGRAM {
                continue;
            }
            let roles: Vec<(Address, Role)> = registry
                .roles(&account.owner, &account.data)
                .map(|(venue, role)| (venue.info().program, role))
                .collect();
            let role = match account.data.len() {
                Pair::LEN | Hylo::LEN => Role::Pool,
                _ if *key == USDC_PAIR => Role::Pool,
                _ => Role::Other,
            };
            assert_eq!(roles, [(PROGRAM, role)], "{name}: {key}");
        }
    }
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
