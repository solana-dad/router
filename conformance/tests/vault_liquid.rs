//! **The liquid unstaker's module against its program.**
//!
//! Every recorded market (a token the pool holds much of, one it holds
//! little of, one it does not trade, one whose stake is not counted this
//! epoch) is opened by the module from the bench's accounts. A sale pins
//! its input and a purchase its output: the module quotes, builds, and the
//! program runs what it built with a slippage of zero, so that a quote one
//! atom off reverts or fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, one_atom_short, quote, recorded, request, swap, unaccounted, venue_refuses,
    with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, LegReq, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_vault_liquid::accounts::{Entry, PoolState};
use dad_venue_vault_liquid::{program, MODULE};

const CASES: &str = "vault-liquid-";

/// The program's own error for an amount past its limit.
const SLIPPAGE: u32 = 6029;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The tokens a market is asked to buy, and to sell.
const LADDER: [u64; 9] = [
    1,
    2,
    1_000,
    1_000_000,
    1_000_000_000,
    33_333_333_333,
    100_000_000_000,
    400_000_000_000,
    2_000_000_000_000,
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

/// The cases whose market trades.
fn trading() -> Vec<(String, Case, Bench)> {
    let mut cases = recorded(CASES);
    cases.retain(|(name, ..)| !name.ends_with("disabled") && !name.ends_with("stale"));
    cases
}

/// A swap of `tokens` of the market's own: sold for all they pay, or
/// bought for what they cost.
fn swap_of(bench: &Bench, pool: &dyn Pool, sale: bool, tokens: u64) -> Result<LegReq, Refusal> {
    let pair = pool.pair();
    let (input, mode) = match sale {
        true => (pair.base.mint, Mode::ExactIn),
        false => (pair.quote.mint, Mode::ExactOut),
    };
    let quoted = quote(bench, pool, &input, tokens, mode, Walk::WIDEST)?;
    assert_eq!(quoted.fee_mint, pair.quote.mint);
    let (gives, pays) = match sale {
        true => (tokens, quoted.amount),
        false => (quoted.amount, tokens),
    };
    Ok(request(bench, pool, &input, gives, pays, mode))
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        for sale in [true, false] {
            let req = swap_of(&fresh, &*pool, sale, 1_000).unwrap();
            let reads = pool.reads(&req.input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{name}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = swap_of(&bench, &*pool, sale, 1_000).unwrap();
                let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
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
    println!("COUNT accounts read {read}, named {named}");
    assert_eq!((read, named), (24, 1_056), "accounts read, accounts named");
}

/// **A swap pays and takes what the module quoted, to the atom**, each way
/// and at every size, on every market that trades; the same swap one atom
/// tighter is refused by the program for its limit. Where the module has no
/// number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = ([0; 2], [0; 2]);
    // The swaps that burnt more than a fifth under what their leg
    // declares, and those that burnt more than it: none.
    let mut short = Vec::new();
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for sale in [true, false] {
            for tokens in LADDER {
                let what = format!("{name}: {tokens}, sold {sale}");
                let mut bench = fresh.clone();
                match swap_of(&fresh, &*pool, sale, tokens) {
                    Ok(req) => {
                        if sale {
                            one_atom_short(&bench, &*pool, &req, SLIPPAGE)
                        } else {
                            let tight = LegReq {
                                amount_in: req.amount_in - 1,
                                ..req
                            };
                            let leg = pool.leg(&tight, &fresh.chain(), &fresh.clock());
                            venue_refuses(&fresh, &*pool, &tight, &leg.unwrap(), SLIPPAGE)
                        }
                        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let moved = (req.amount_in, req.amount_out);
                        holds(&bench, &case, &*pool, &req, &ran, moved)
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let units = ran.leg_units();
                        let declared = u64::from(ran.leg.compute_units);
                        if declared * 5 < units * 6 {
                            short.push(format!("{what}: burnt {units} of the {declared} declared"));
                        }
                        println!("{what}: {moved:?}, burnt {units} of {declared}");
                        ran_all[usize::from(sale)] += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let (input, gives, pays, mode) = match sale {
                            true => (pair.base.mint, tokens, 1, Mode::ExactIn),
                            false => (pair.quote.mint, 1 << 50, tokens, Mode::ExactOut),
                        };
                        let req = request(&bench, &*pool, &input, gives, pays, mode);
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .err()
                            .unwrap_or_else(|| panic!("{what}: no price, and the program ran it"));
                        println!("{what}: refused by both: {why}");
                        refused[usize::from(sale)] += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("COUNT ran {ran_all:?}, refused {refused:?}");
    assert_eq!(short, Vec::<String>::new(), "declarations that are off");
    assert_eq!(
        (ran_all, refused),
        ([21, 21], [6, 6]),
        "purchases and sales that ran, that both refused"
    );
}

/// **A leg for another wallet pays that wallet**, each way, and what the
/// descriptor says of the venue holds on it; and one another wallet pays
/// the fees of costs the trader the swap's amounts only.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    const TOKENS: u64 = 1_000_000;
    let mut paid_all = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for sale in [true, false] {
            let what = format!("{name}: sold {sale}, for another wallet");
            let mut bench = fresh.clone();
            let mut req = swap_of(&bench, &*pool, sale, TOKENS).unwrap();
            assert!(
                MODULE.info().pays_another_wallet(&pair, &req.input),
                "{what}"
            );
            if sale {
                let (chain, clock) = (fresh.chain(), fresh.clock());
                check::descriptor(&MODULE, &*pool, &req, &ANOTHER, &chain, &clock)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
            }
            req.recipient = ANOTHER;
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(
                &bench,
                &case,
                &*pool,
                &req,
                &ran,
                (req.amount_in, req.amount_out),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
            let paid = ran.outcome.tokens[&ran.leg.destination].1.unwrap();
            assert_eq!(
                (paid.owner, paid.amount),
                (ANOTHER, req.amount_out),
                "{what}"
            );

            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let trader = bench.trader;
            let lamports = bench.account(&trader).unwrap().lamports;
            let req = swap_of(&bench, &*pool, sale, TOKENS).unwrap();
            swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                bench.account(&trader).unwrap().lamports,
                lamports,
                "{what}: the trader's lamports"
            );
            paid_all += 1;
        }
    }
    println!("COUNT legs for another wallet {paid_all}");
    assert_eq!(paid_all, 6, "legs for another wallet");
}

/// **The input a sale says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program sells, and it
/// pays what the module quotes for that amount. A purchase goes verbatim.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let mut bench = fresh.clone();
        let mut req = swap_of(&fresh, &*pool, true, 10_000_000).unwrap();
        req.amount_out = 1;
        let other = swap_of(&fresh, &*pool, true, 3_333_333).unwrap();
        let ran = with_input(&mut bench, &*pool, &req, other.amount_in)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let moved = (other.amount_in, other.amount_out);
        holds(&bench, &case, &*pool, &req, &ran, moved)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let bought = swap_of(&fresh, &*pool, false, 1_000).unwrap();
        let leg = pool.leg(&bought, &fresh.chain(), &fresh.clock()).unwrap();
        assert_eq!(leg.amount_in_at, None, "{name}");
    }
}

/// `bench` with `bytes` written at `at` of the account `key`.
fn written(bench: &Bench, key: &Address, at: usize, bytes: &[u8]) -> Bench {
    let mut bench = bench.clone();
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
    bench
}

/// **What stops the market stops it for both**: each switch and limit of
/// the entry, the pool, the count of its tokens and the stake pool, written
/// to the last value that trades and to the first that does not.
#[test]
fn what_stops_a_market_stops_it_for_both() {
    const TOKENS: u64 = 1_000_000_000;
    let (_, case, fresh) = recorded("vault-liquid-jupsol").remove(0);
    let key = pool_of(&case);
    let opened = open(&fresh, &case);
    let entry = Entry::decode(&case.accounts[&key].data).unwrap();
    let state = PoolState::decode(&case.accounts[&entry.pool].data).unwrap();
    let counted = program::inventory(&entry.pool).unwrap();
    let epoch = fresh.clock().epoch;
    let cost = swap_of(&fresh, &*opened, false, TOKENS).unwrap().amount_in;
    let halted = |epoch: u64| [&[1u8][..], &epoch.to_le_bytes()].concat();
    let word = |n: u64| n.to_le_bytes().to_vec();
    let far = entry.recorded.unwrap() * 2;
    let rates: Vec<u8> = (0..5).flat_map(|_| far.to_le_bytes()).collect();
    // What, where, the bytes, and whether a sale and a purchase run.
    let table = [
        ("disabled", key, Entry::ENABLED_AT, vec![0], [false; 2]),
        ("far from its rate", key, 184, rates, [false; 2]),
        ("halted now", entry.pool, 275, halted(epoch), [false; 2]),
        (
            "halted of late",
            entry.pool,
            275,
            halted(epoch - 4),
            [false; 2],
        ),
        (
            "halted long ago",
            entry.pool,
            275,
            halted(epoch - 5),
            [true; 2],
        ),
        ("never in an epoch", entry.pool, 256, vec![0], [false; 2]),
        ("past an epoch", entry.pool, 256, vec![101], [false; 2]),
        (
            "a cost at the least",
            entry.pool,
            265,
            word(cost),
            [true; 2],
        ),
        (
            "one under it",
            entry.pool,
            265,
            word(cost + 1),
            [true, false],
        ),
        ("no SOL", entry.pool, 179, word(0), [false, true]),
        (
            "under its full",
            entry.pool,
            179,
            word(state.full / 3),
            [true; 2],
        ),
        ("counted before", counted, 48, word(epoch - 1), [false; 2]),
        ("being counted", counted, 73, vec![1], [false; 2]),
        (
            "a stale stake",
            entry.stake_pool,
            274,
            word(epoch - 1),
            [false; 2],
        ),
    ];
    for (what, at, place, bytes, runs) in table {
        let bench = written(&fresh, &at, place, &bytes);
        let pool = open(&bench, &case);
        for (sale, runs) in [true, false].into_iter().zip(runs) {
            let what = format!("{what}, sold {sale}");
            let answer = swap_of(&bench, &*pool, sale, TOKENS);
            assert_eq!(answer.is_ok(), runs, "{what}: {answer:?}");
            // A leg refused is built on the market as it was.
            let req = match answer {
                Ok(req) => req,
                Err(_) => {
                    let mut req = swap_of(&fresh, &*opened, sale, TOKENS).unwrap();
                    req.slippage_bps = 5_000;
                    req
                }
            };
            let side = pool.pair().side(&req.input).unwrap();
            let leg = opened.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let mut bench = bench.clone();
            let trader = bench.trader;
            bench
                .fund(&trader, &req.input, &side.token_program, 2 * req.amount_in)
                .unwrap();
            let received = bench.run(&leg).map(|ran| ran.token_delta(&leg.destination));
            assert_eq!(received.is_ok(), runs, "{what}: {received:?}");
            if let Ok(received) = received {
                assert_eq!(received, i128::from(req.amount_out), "{what}");
            }
        }
    }
}

/// **A market recorded as it does not trade says so**: a token the pool
/// does not trade, and one whose stake pool counts no more.
#[test]
fn a_market_that_does_not_trade_is_inactive() {
    for name in ["vault-liquid-disabled", "vault-liquid-stale"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let pool = open(&fresh, &case);
        for sale in [true, false] {
            let answer = swap_of(&fresh, &*pool, sale, 1_000_000);
            assert!(
                matches!(answer, Err(Refusal::Inactive(_))),
                "{name}: {answer:?}"
            );
        }
        let account = &case.accounts[&pool_of(&case)];
        let trades = MODULE.trading(Role::Pool, &account.data);
        assert_eq!(trades, Some(name.ends_with("stale")), "{name}");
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
    let (_, case, _) = recorded("vault-liquid-jupsol").remove(0);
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
    assert_eq!(images, 20, "images held to the chain's");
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
