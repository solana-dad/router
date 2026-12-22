//! **The send.fun AMM module against its program.**
//!
//! Every recorded pool (the two that hold wrapped SOL on mainnet) is opened
//! by the module from the bench's accounts. The module quotes, builds, and
//! the program runs what it built with a slippage of zero: a quote one atom
//! above what the program pays fails its comparison. Where the module has
//! no number the program refuses the trade.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_the_venues, names, one_atom_short, quote, recorded, request, swap, swap_alone,
    trades_by_its_bytes, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_sendfun_amm::accounts::{PartnerConfig, PoolState};
use dad_venue_sendfun_amm::program::{no_partner_config, PROGRAM};
use dad_venue_sendfun_amm::MODULE;

const CASES: &str = "sendfun-amm-";

/// The program's own error for a trade paid under its minimum
/// (`SlippageExceeded`).
const UNDER_THE_MINIMUM: u32 = 6_001;

/// The program's error for a trade of a paused pool (`PoolPaused`).
const PAUSED: u32 = 6_000;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pool is asked for, each way: from an atom to more than
/// any pool holds.
const LADDER: [u64; 9] = [
    1,
    1_000,
    1_000_003,
    100_000_000,
    10_000_000_000,
    80_000_000_000,
    10_000_000_000_000,
    1_000_000_000_000_000,
    100_000_000_000_000_000,
];

/// The pool of a case: the one account of it that is one.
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
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{name}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
                let leg = pool
                    .leg(&req, &bench.chain(), &bench.clock())
                    .unwrap_or_else(|decline| panic!("{name}: {decline}"));
                let keys = names(&leg);
                named += keys.len();
                assert_eq!(
                    unaccounted(&case, &bench, keys),
                    [],
                    "{name}: wallet {who}: named"
                );
            }
        }
    }
    assert_eq!((read, named), (4, 768), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the trader receives the quote and gives the
/// amount, and the same swap asked for one atom more is refused by the
/// program for its limit. Where the module has no number, the program
/// refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut most_buy, mut most_sale) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        one_atom_short(&bench, &*pool, &req, UNDER_THE_MINIMUM)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(
                            ran.outcome.token_delta(&ran.leg.destination),
                            i128::from(quoted.amount),
                            "{what}: paid"
                        );
                        assert_eq!(
                            -ran.outcome.token_delta(&ran.leg.source),
                            i128::from(amount),
                            "{what}: taken"
                        );
                        let units = ran.leg_units();
                        if buy {
                            most_buy = most_buy.max(units);
                        } else {
                            most_sale = most_sale.max(units);
                        }
                        println!("{what}: {} out, burnt {units}", quoted.amount);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        // No number: the program refuses the swap of the
                        // amount for an atom.
                        let mut bench = fresh.clone();
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let Ok(sent) = swap(&mut bench, &*pool, &req) else {
                            panic!("{what}: no leg");
                        };
                        assert!(sent.outcome.is_err(), "{what}: the program ran it");
                        refused += 1;
                    }
                    Err(refusal) => panic!("{what}: {refusal}"),
                }
            }
        }
    }
    println!("the most a buy burnt {most_buy}, a sale {most_sale}");
    assert_eq!((ran_all, refused), (30, 6), "swaps run, refused by both");
}

/// The two trades the proofs below run on each pool.
const TRADES: [(bool, u64, u64); 2] = [
    (true, 1_000_000_000, 2_345_678_901),
    (false, 10_000_000_000_000, 12_345_678_901_234),
];

/// **Another wallet pays**: the fee and the token accounts are the payer's,
/// the amounts the trader's, sent beside the creation of the token accounts
/// and alone. **Another wallet is not paid**: the leg declines it.
#[test]
fn another_wallet_pays_and_none_is_paid() {
    let (mut declined, mut paying) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, amount, _) in TRADES {
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            let what = format!("{name}: {amount} of {input}");
            let q = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let req = LegReq {
                recipient: ANOTHER,
                ..request(&fresh, &*pool, &input, amount, q.amount, Mode::ExactIn)
            };
            assert!(
                matches!(
                    pool.leg(&req, &fresh.chain(), &fresh.clock()),
                    Err(Decline::Recipient(_))
                ),
                "{what}"
            );
            declined += 1;
            for alone in [false, true] {
                let mut bench = fresh.clone();
                bench.payer = ANOTHER;
                let req = request(&bench, &*pool, &input, amount, q.amount, Mode::ExactIn);
                let sent = if alone {
                    swap_alone(&mut bench, &*pool, &req)
                } else {
                    swap(&mut bench, &*pool, &req)
                };
                let ran = sent
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, q.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                paying += 1;
            }
        }
    }
    assert_eq!((declined, paying), (4, 8));
}

/// **The leg's input is where it says**: another amount written at
/// `amount_in_at` is the amount traded, and the quote of that amount is
/// what the program pays; a minimum of zero is the request's, which the
/// program takes.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut moved = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, amount, other) in TRADES {
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            let then = quote(&fresh, &*pool, &input, other, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, 0, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, other)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            let req = LegReq {
                amount_in: other,
                ..req
            };
            holds(&bench, &case, &*pool, &req, &ran, (other, then.amount))
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            moved += 1;
        }
    }
    assert_eq!(moved, 4);
}

/// **A trade burns no more than its leg declares, whoever trades**, and
/// what is declared over it is bounded.
#[test]
fn a_trade_burns_what_its_leg_declares_for_every_wallet() {
    let (mut ran_all, mut least, mut most) = (0, u64::MAX, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, amount, _) in TRADES {
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            for who in 0..WALLETS {
                let mut bench = fresh.as_wallet(who);
                let q = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
                let req = request(&bench, &*pool, &input, amount, q.amount, Mode::ExactIn);
                let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
                let (declared, burnt) = (u64::from(ran.leg.compute_units), ran.leg_units());
                let spare = declared.checked_sub(burnt).unwrap_or_else(|| {
                    panic!("{name}: wallet {who}: {burnt} of {declared}");
                });
                (least, most) = (least.min(spare), most.max(spare));
                ran_all += 1;
            }
        }
    }
    println!("spare: {least} to {most}");
    assert!(most <= 6_000, "{most} units declared and not burnt");
    assert_eq!(ran_all, 32);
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
            if info.proved.iter().any(|b| b.program == *program) {
                cases_ran.insert((*program, build.sha256, build.deployed_slot));
                assert!(
                    info.proved.iter().any(|b| b.program == *program
                        && b.sha256 == build.sha256
                        && b.deployed_slot == build.deployed_slot),
                    "{name}: {program} deployed at {} with SHA-256 {} is not in the module's \
                     `proved`",
                    build.deployed_slot,
                    build.sha256_hex()
                );
            }
        }
        assert!(case.programs.contains_key(&PROGRAM), "{name}");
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
    assert_eq!(images, 8, "images held to the chain's");
    assert_eq!((info.proved.len(), cases_ran.len()), (1, 1));
}

/// **What each recorded pool says before it is opened** holds against the
/// pool opened from it, and what it works out against its quotes, on every
/// case; and its account is told for what it is by this module.
#[test]
fn the_bytes_and_what_is_worked_out_hold_on_every_case() {
    let mut held = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let chain = fresh.chain();
        let clock = fresh.clock();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        trades_by_its_bytes(&MODULE, &fresh, &*pool, true, &name).unwrap();
        held += 1;
    }
    assert_eq!(held, 2, "cases held");
}

/// **A pair's pool is derived from its coin**, and the coin of a case
/// opens its pool.
#[test]
fn a_coins_pool_is_derived_from_the_coin() {
    let mut derived = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let state = PoolState::decode(&case.accounts[&key].data).unwrap();
        let candidates = MODULE.derive(&state.base_mint);
        assert_eq!(candidates.len(), 1, "{name}");
        assert_eq!(candidates[0].pool, key, "{name}");
        MODULE
            .open(&candidates[0], &fresh.chain())
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        derived += 1;
    }
    assert_eq!(derived, 2);
}

/// **A paused pool is refused by both**: the pool written paused answers no
/// quote either way, and the trade built before is refused by the program.
#[test]
fn a_paused_pool_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let mut paused = fresh.clone();
        let mut account = paused.account(&key).unwrap();
        account.data[PoolState::STATUS_AT] = 1;
        paused.svm.set_account(key, account).unwrap();
        let after = open(&paused, &case);
        trades_by_its_bytes(&MODULE, &paused, &*after, false, &name).unwrap();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            assert!(
                matches!(
                    quote(
                        &paused,
                        &*after,
                        &input,
                        1_000_000,
                        Mode::ExactIn,
                        Walk::WIDEST
                    ),
                    Err(Refusal::Inactive(_))
                ),
                "{what}"
            );
            let req = request(&fresh, &*pool, &input, 1_000_000, 0, Mode::ExactIn);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let mut bench = paused.clone();
            bench.create_token_accounts(&leg).unwrap();
            let side = pair.side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, 1_000_000)
                .unwrap();
            let why = bench.run(&leg).unwrap_err();
            assert!(is_the_venues(&why, &PROGRAM, PAUSED), "{what}: {why}");
            refused += 1;
        }
    }
    assert_eq!(refused, 4);
}

/// **The rates are the ones the platform's partner config holds**: written
/// there, a quote is still what the program pays to the atom, each way. A
/// config whose fees leave nothing of a trade, one that is not a config, and
/// none at all are refused by both.
#[test]
fn a_trade_pays_the_rates_the_platforms_config_holds() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let state = PoolState::decode(&case.accounts[&pool.key()].data).unwrap();
        let key = no_partner_config(&state.platform_config).unwrap();
        let held = fresh.account(&key).unwrap();
        let with = |rates: Option<(u16, u16)>| {
            let mut account = held.clone();
            match rates {
                Some((protocol, lp)) => {
                    for (at, rate) in [
                        (PartnerConfig::PROTOCOL_FEE_AT, protocol),
                        (PartnerConfig::LP_FEE_AT, lp),
                    ] {
                        account.data[at..at + 2].copy_from_slice(&rate.to_le_bytes());
                    }
                }
                None => account.data[0] ^= 1,
            }
            let mut bench = fresh.clone();
            bench.svm.set_account(key, account).unwrap();
            bench
        };
        for input in [pair.quote.mint, pair.base.mint] {
            for (protocol, lp) in [(0, 0), (100, 0), (5, 3), (0, 37), (251, 1), (4_999, 1_001)] {
                let then = with(Some((protocol, lp)));
                for amount in [1_000_003, 1_000_000_007, 77_000_000_000_003] {
                    let what = format!("{name}: {protocol} and {lp}: {amount} of {input}");
                    let q = match quote(&then, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    {
                        Ok(q) => q,
                        Err(why) => panic!("{what}: {why}"),
                    };
                    let mut bench = then.clone();
                    let req = request(&bench, &*pool, &input, amount, q.amount, Mode::ExactIn);
                    one_atom_short(&bench, &*pool, &req, UNDER_THE_MINIMUM)
                        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                    let ran = swap(&mut bench, &*pool, &req)
                        .unwrap()
                        .ran()
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    holds(&bench, &case, &*pool, &req, &ran, (amount, q.amount))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    ran_all += 1;
                }
            }
            let mut none = fresh.clone();
            none.svm.set_account(key, Default::default()).unwrap();
            for (why, mut bench) in [
                ("the whole", with(Some((9_990, 0)))),
                ("not a config", with(None)),
                ("none", none),
            ] {
                let what = format!("{name}: {why}: {input}");
                let q = quote(
                    &bench,
                    &*pool,
                    &input,
                    1_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST,
                );
                assert!(q.is_err(), "{what}");
                // One atom at least: at the whole, a sale is run for nothing.
                let req = request(&fresh, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
                let sent = swap(&mut bench, &*pool, &req).unwrap();
                assert!(sent.outcome.is_err(), "{what}: the program ran it");
                refused += 1;
            }
        }
    }
    assert_eq!((ran_all, refused), (72, 12));
}
