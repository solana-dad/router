//! **The Jupiter Lend Earn module against its program.**
//!
//! Every market with a deposit in it (USDC, USDT, SOL, EURC, JupUSD and
//! USDS under the token program, USDG and one more under Token-2022) is
//! opened by the module from the bench's accounts. The module quotes,
//! builds, and the program runs what it built with a slippage of zero: a
//! quote one atom above what the program pays reverts, one atom below
//! fails the comparison; the same of a withdrawal that pins its output.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, one_atom_short, quote, recorded, request, swap, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Decline, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_jup_earn::{program, MODULE};
use dad_venue_juplend::accounts::{Position, Reserve};
use dad_venue_juplend::program::{account as market, MARKET_PROGRAM};

const READ_NAMED: (usize, usize) = (58, 2_744);
const RAN_REFUSED: (usize, usize) = (90, 22);
const OTHER_PAYER: usize = 14;
const WRITTEN: (usize, usize) = (14, 0);
const IMAGES: usize = 42;
const PINNED: (usize, usize) = (63, 21);
const LATER: usize = 70;
/// The markets whose vault pays past what is not lent.
const PAST: usize = 6;

/// The program's own error for an input over its maximum.
const EXCEEDED_INPUT: u32 = 6002;

const CASES: &str = "jup-earn-";

/// The program's own error for an output under its minimum.
const EXCEEDED_SLIPPAGE: u32 = 6001;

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
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!((quoted.fee_mint, quoted.fee_amount), (input, 0), "{what}");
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

/// The first amount of the ladder the market prices for `input` from a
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
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input} for another wallet");
            assert!(!MODULE.info().pays_another_wallet(&pair, &input), "{what}");
            let mut bench = fresh.clone();
            let amount = 1_000_000;
            let pays = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why}"))
                .amount;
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
    assert_eq!(refused, OTHER_PAYER, "legs for another wallet");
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

/// **A swap with its output pinned takes what the module quoted, to the
/// atom**, and delivers the output exactly; the same swap allowed one atom
/// less is refused by the program for its limit. Where the module has no
/// number, the program refuses the swap.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let to_the_token = pair.base.mint;
        let the_other_way = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            1_000_000,
            Mode::ExactOut,
            Walk::WIDEST,
        );
        assert!(
            matches!(the_other_way, Err(Refusal::Unsupported(_))),
            "{name}: {the_other_way:?}"
        );
        for input in [to_the_token] {
            for out in LADDER.into_iter().chain([9, 10, 11, 12_345_678]) {
                let what = format!("{name}: {out} for {input}");
                let mut bench = fresh.clone();
                let mut req = request(&bench, &*pool, &input, 1 << 40, out, Mode::ExactOut);
                match quote(&fresh, &*pool, &input, out, Mode::ExactOut, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!((quoted.fee_mint, quoted.fee_amount), (input, 0), "{what}");
                        req.amount_in = quoted.amount;
                        one_atom_short(&fresh, &*pool, &req, EXCEEDED_INPUT)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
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

/// **The most a market gives is the most the program gives, to the
/// atom.** With the market's limit on withdrawals written a thousand tokens
/// away, the largest redemption the module prices runs, and one atom more is
/// refused by both. As recorded, the limit is what the lending market has
/// that is not lent: the program goes on past it into what its vault earned,
/// which the module leaves out, and never takes less than the module says.
#[test]
fn the_last_atom_of_a_market_is_the_programs() {
    let mut past = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let input = pool.pair().base.mint;
        let most_of = |bench: &Bench| {
            let priced =
                |amount| quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_ok();
            let (mut most, mut over) = (1_000, 1u64 << 60);
            assert!(priced(most) && !priced(over), "{name}");
            while over - most > 1 {
                let middle = most + (over - most) / 2;
                if priced(middle) {
                    most = middle;
                } else {
                    over = middle;
                }
            }
            most
        };
        let runs = |bench: &Bench, amount| {
            let mut bench = bench.clone();
            let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
            swap(&mut bench, &*pool, &req).unwrap().ran()
        };
        let most = most_of(&fresh);
        println!("{name}: the most is {most}");
        runs(&fresh, most).unwrap_or_else(|why| panic!("{name}: {most}: {why}"));
        let vault = held(&case, |data| {
            Reserve::decode(data).map(|reserve| reserve.vault)
        })
        .1;
        let vault = fresh.account(&vault).unwrap();
        let vault = u64::from_le_bytes(vault.data[64..72].try_into().unwrap());
        if let Ok(ran) = runs(&fresh, most + 1) {
            let paid = ran.outcome.token_delta(&ran.leg.destination);
            assert!(paid <= i128::from(vault), "{name}: {paid} of {vault}");
            past += 1;
        }

        let mut near = fresh.clone();
        let (key, position) = held(&case, Position::supplied);
        let mut account = near.account(&key).unwrap();
        let limit = u64::try_from(position.amount).unwrap() - 1_000_000_000;
        account.data[81..89].copy_from_slice(&limit.to_le_bytes());
        // What the program keeps beside it for the limit after this one.
        account.data[89..97].copy_from_slice(&500_000_000u64.to_le_bytes());
        account.data[97..105].copy_from_slice(&near.clock().unix_timestamp.to_le_bytes());
        account.data[111..115].copy_from_slice(&3_600u32.to_le_bytes());
        near.svm.set_account(key, account).unwrap();
        let most = most_of(&near);
        assert!(most < 1_100_000_000, "{name}: {most}");
        runs(&near, most).unwrap_or_else(|why| panic!("{name}: {most} by the limit: {why}"));
        let why = runs(&near, most + 1).err();
        assert!(why.is_some(), "{name}: an atom past {most}, by the limit");
    }
    println!("COUNT past what is not lent {past}");
    assert_eq!(
        past, PAST,
        "markets whose vault pays past the module's most"
    );
}

/// The account of `case` that the lending market owns and `read` reads.
fn held<T>(case: &Case, read: impl Fn(&[u8]) -> Option<T>) -> (Address, T) {
    (case.accounts.iter())
        .filter(|(_, account)| account.owner == MARKET_PROGRAM)
        .find_map(|(key, account)| Some((*key, read(&account.data)?)))
        .expect("an account of the lending market")
}

/// **The rate moves with the clock as the program moves it**: a second, an
/// hour, a month and a year after the case, past the end of the rewards of
/// the markets that have them, a swap each way pays its quote to the atom,
/// and never less for the interest-bearing token than the time before.
#[test]
fn a_later_swap_pays_the_rate_of_its_second() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let mut before = 0;
        for seconds in [0, 1, 3_600, 30 * 86_400, 365 * 86_400] {
            let mut later = fresh.clone();
            later.advance(seconds);
            for input in [pair.quote.mint, pair.base.mint] {
                let what = format!("{name}: {input}, {seconds} s later");
                let amount = 100_000_000;
                let pays = quote(&later, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .unwrap_or_else(|why| panic!("{what}: {why}"))
                    .amount;
                if input == pair.base.mint {
                    assert!(pays >= before, "{what}: {pays} after {before}");
                    before = pays;
                }
                let mut bench = later.clone();
                let req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
                one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                let received = ran.outcome.token_delta(&ran.leg.destination);
                assert_eq!(received, i128::from(pays), "{what}");
                ran_all += 1;
            }
        }
    }
    println!("COUNT later {ran_all}");
    assert_eq!(ran_all, LATER, "swaps after the case");
}

/// **A market the lending market paused trades for neither**: `inactive`
/// for the module, and the swap built while it traded is refused by the
/// program, each way.
#[test]
fn a_paused_market_is_refused_by_both() {
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let mut paused = fresh.clone();
        let mut written = 0;
        for (key, account) in &case.accounts {
            if account.owner != MARKET_PROGRAM
                || !account.data.starts_with(&market::SUPPLY_POSITION)
            {
                continue;
            }
            let mut account = paused.account(key).unwrap();
            *account.data.last_mut().unwrap() = 1;
            paused.svm.set_account(*key, account).unwrap();
            written += 1;
        }
        assert_eq!(written, 1, "{name}: positions");
        for input in [pair.quote.mint, pair.base.mint] {
            let answer = quote(
                &paused,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert!(
                matches!(answer, Err(Refusal::Inactive(_))),
                "{name}: {answer:?}"
            );
            let mut bench = paused.clone();
            let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req).unwrap().ran();
            assert!(ran.is_err(), "{name}: {input}: the program ran it");
        }
    }
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_juplend::MODULE,
        &dad_venue_stableswap::MODULE,
        &dad_venue_stabble_stable::MODULE,
        &dad_venue_saber::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("jup-earn-usdc").remove(0);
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
        (3, 3),
        "builds the module names, builds the cases ran"
    );
}
