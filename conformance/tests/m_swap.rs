//! **The M Swap module against its program**, and those of the dollars it
//! swaps.
//!
//! One case holds the program's account and the five dollars the module
//! trades: every pair of them is opened. The module quotes either side,
//! builds, and the programs run what it built. The instruction carries no
//! least output, so what is burnt and what is minted are compared with the
//! quote. Then the same as M earns, and with each account that stops a swap
//! turned.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::pairs::held_by;
use dad_conformance::proof::{
    holds, names, quote, recorded, request, swap, swap_alone, trades_by_its_bytes, unaccounted,
};
use dad_conformance::{Bench, Case};
use dad_venue::{
    check, Address, Clock, Kept, LegReq, Mode, Pool, Query, Refusal, Role, Venue, Walk,
};
use dad_venue_m_swap::accounts::index_of_m;
use dad_venue_m_swap::program::{Dollar, Yield, DOLLARS, M, M_ACCOUNT, PAIRS, POOL, PROGRAM};
use dad_venue_m_swap::MODULE;

// COUNTS

const CASES: &str = "m-swap-";

const READ_NAMED: (usize, usize) = (160, 4_960);
const RAN_REFUSED: (usize, usize) = (312, 128);
const EARNED: (usize, usize) = (1_240, 160);
const STOPPED: usize = 156;
const IMAGES: usize = 9;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

const MODES: [Mode; 2] = [Mode::ExactIn, Mode::ExactOut];

/// The amounts a pair is asked for, each way and either side: from an atom,
/// which is less than one of M, to more than there is of any dollar.
const LADDER: [u64; 11] = [
    1,
    2,
    7,
    1_000,
    1_234_567,
    50_000_000,
    1_000_000_007,
    1_000_000_000_000,
    5_000_000_000_000,
    60_000_000_000_000,
    1_000_000_000_000_000,
];

/// The pairs of a case, opened from the bench as it is now.
fn pools(bench: &Bench, case: &Case) -> Vec<Arc<dyn Pool>> {
    held_by(&MODULE, case, &POOL)
        .iter()
        .map(|candidate| {
            MODULE
                .open(candidate, &bench.chain())
                .unwrap_or_else(|refusal| panic!("{candidate:?}: {refusal}"))
        })
        .collect()
}

/// Every way of every pair of a case.
fn ways(bench: &Bench, case: &Case) -> Vec<(Arc<dyn Pool>, Address)> {
    let of = |pool: Arc<dyn Pool>| {
        let pair = pool.pair();
        [pair.quote.mint, pair.base.mint].map(|input| (pool.clone(), input))
    };
    pools(bench, case).into_iter().flat_map(of).collect()
}

/// The dollar of `mint`.
fn dollar(mint: &Address) -> &'static Dollar {
    DOLLARS.iter().find(|dollar| dollar.mint == *mint).unwrap()
}

/// The account at `key` with `bytes` written at `at`.
fn write(bench: &mut Bench, key: Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(&key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(key, account).unwrap();
}

/// Where the 32 bytes of `field` are in the account at `key`.
fn place(bench: &Bench, key: &Address, field: &Address) -> usize {
    let data = bench.account(key).unwrap().data;
    let mut windows = data.windows(32);
    windows.position(|bytes| bytes == field.as_ref()).unwrap()
}

/// **The module and the programs agree** on a swap of `amount` of a side:
/// what the module quotes is burnt and minted to the atom, and within what
/// its leg declares; what it refuses, the programs refuse, sent for what the
/// amount is worth. The units burnt, where it ran.
fn agree(
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    input: &Address,
    (amount, mode): (u64, Mode),
    what: &str,
) -> Option<u64> {
    let answer = quote(bench, pool, input, amount, mode, Walk::WIDEST);
    let other = match &answer {
        Ok(quoted) => quoted.amount,
        Err(Refusal::NoDepth | Refusal::Inactive(_) | Refusal::Degenerate(_)) => pool
            .at_spot(&Query {
                accounts: &bench.chain(),
                clock: &bench.clock(),
                input: *input,
                amount,
                mode,
                walk: Walk::WIDEST,
            })
            .unwrap_or(amount)
            .max(1),
        Err(refusal) => panic!("{what}: {refusal}"),
    };
    let (gives, takes) = match mode {
        Mode::ExactIn => (amount, other),
        Mode::ExactOut => (other, amount),
    };
    let mut bench = bench.clone();
    let req = request(&bench, pool, input, gives, takes, mode);
    let ran = swap(&mut bench, pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran();
    match (answer, ran) {
        (Ok(quoted), Ok(ran)) => {
            assert_eq!((quoted.fee_mint, quoted.fee_amount), (*input, 0), "{what}");
            holds(&bench, case, pool, &req, &ran, (gives, takes))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let paid = -ran.outcome.token_delta(&ran.leg.source);
            let received = ran.outcome.token_delta(&ran.leg.destination);
            assert_eq!(
                (paid, received),
                (i128::from(gives), i128::from(takes)),
                "{what}: burnt and minted"
            );
            assert_eq!(ran.outcome.token_delta(&M_ACCOUNT), 0, "{what}: M left");
            let (units, declared) = (ran.leg_units(), u64::from(ran.leg.compute_units));
            assert!(
                declared * 5 >= units * 6,
                "{what}: burnt {units} of the {declared} declared"
            );
            Some(units)
        }
        (Err(_), Err(_)) => None,
        (Ok(_), Err(why)) => panic!("{what}: quoted {gives} for {takes}: {why}"),
        (Err(refusal), Ok(_)) => panic!("{what}: the module says {refusal}, the program ran it"),
    }
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent. Every pair the module knows is there, and trades by the
/// account's bytes.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        assert_eq!(pools(&fresh, &case).len(), usize::from(PAIRS), "{name}");
        for (pool, input) in ways(&fresh, &case) {
            let what = format!("{name}: {input}");
            trades_by_its_bytes(&MODULE, &fresh, &*pool, true, &what).unwrap();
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

/// **A swap burns and mints what the module quoted, to the atom**, each way
/// of every pair, either side given, at every size. Where the module has no
/// number, the programs refuse the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    for (name, case, fresh) in recorded(CASES) {
        for (pool, input) in ways(&fresh, &case) {
            for (amount, mode) in LADDER.iter().flat_map(|of| MODES.map(|mode| (*of, mode))) {
                let what = format!("{name}: {amount} of {input}, {mode:?}");
                match agree(&fresh, &case, &*pool, &input, (amount, mode), &what) {
                    Some(units) => {
                        least = least.min(units);
                        most = most.max(units);
                        ran += 1;
                    }
                    None => refused += 1,
                }
            }
        }
    }
    println!("COUNT a swap burnt {least} to {most} compute units; ran {ran}, refused {refused}");
    assert_eq!(
        (ran, refused),
        RAN_REFUSED,
        "swaps to the atom, refused by both"
    );
}

/// The bench with M's multiplier `part` millionths over what it was.
fn earned(fresh: &Bench, part: u64) -> Bench {
    let mut bench = fresh.clone();
    let mint = bench.account(&M).unwrap().data;
    // The multiplier set last, of the extension of 56 bytes after its type
    // and length.
    let at = mint.windows(4).position(|head| head == [25, 0, 56, 0]);
    let at = at.unwrap() + 4 + 48;
    let was = f64::from_le_bytes(mint[at..at + 8].try_into().unwrap());
    let now = was * (1.0 + part as f64 / 1e6);
    write(&mut bench, M, at, &now.to_le_bytes());
    let index = index_of_m(&bench.account(&M).unwrap().data).unwrap();
    assert!((index as f64 / 1e12 - now).abs() < 1e-11);
    bench
}

/// **A dollar worth more as M earns is worth what its program counts in the
/// swap itself**: at a multiplier M has not reached yet, small and large,
/// every swap is still to the atom.
#[test]
fn a_swap_after_m_earned_is_to_the_atom() {
    let (mut ran, mut refused, mut most) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for part in [0, 1, 97, 5_003, 250_000] {
            let bench = earned(&fresh, part);
            for (pool, input) in ways(&bench, &case) {
                for (amount, mode) in [1, 2, 3, 19, 20, 1_000_003, 777_777_777_777]
                    .into_iter()
                    .flat_map(|of| MODES.map(|mode| (of, mode)))
                {
                    let what = format!("{name}, M earned {part}: {amount} of {input}, {mode:?}");
                    match agree(&bench, &case, &*pool, &input, (amount, mode), &what) {
                        Some(units) => {
                            most = most.max(units);
                            ran += 1;
                        }
                        None => refused += 1,
                    }
                }
            }
        }
    }
    println!("COUNT earned: ran {ran}, refused {refused}, burnt {most} at most");
    assert_eq!((ran, refused), EARNED, "swaps to the atom, refused by both");
}

/// Whether a sale of `input` may leave some of it with the trader: said
/// of the dollar, whatever the amount and the state.
fn leaves(pool: &dyn Pool, input: &Address) -> bool {
    let clock = Clock {
        slot: 0,
        unix_timestamp: 0,
        epoch: 0,
    };
    let kept = pool.keeps_input(&Query {
        accounts: &(),
        clock: &clock,
        input: *input,
        amount: 1,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    });
    kept != Kept::Nothing
}

/// **A sale of the dollar that earns, built before M earned, takes less of
/// it and pays what it said**; a purchase takes what it said and pays less.
#[test]
fn a_swap_built_before_m_earned_takes_no_more_than_it_said() {
    for (_, case, fresh) in recorded(CASES) {
        for (pool, input) in ways(&fresh, &case) {
            let amount = 1_000_000_000;
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
            let pays = quoted.unwrap().amount;
            let mut bench = earned(&fresh, 5_003);
            let req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
            let paid = -ran.outcome.token_delta(&ran.leg.source);
            let received = ran.outcome.token_delta(&ran.leg.destination);
            let (amount, pays) = (i128::from(amount), i128::from(pays));
            let sells = dollar(&input).earns == Yield::Scaled;
            let buys = pool.pair().base.mint != input
                && dollar(&pool.pair().base.mint).earns == Yield::Scaled;
            assert_eq!(leaves(&*pool, &input), sells);
            assert_eq!((paid < amount, received == pays), (sells, !buys));
            assert!(paid <= amount && received <= pays);
        }
    }
}

/// **The program pays any wallet's account**, and the leg names nobody else
/// as a signer; the descriptor's facts hold on every way.
#[test]
fn another_wallet_is_paid() {
    for (name, case, fresh) in recorded(CASES) {
        for (pool, input) in ways(&fresh, &case) {
            let what = format!("{name}: {input} for another wallet");
            let amount = 1_000_000;
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
            let pays = quoted.unwrap().amount;
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            let (chain, clock) = (fresh.chain(), fresh.clock());
            check::descriptor(&MODULE, &*pool, &req, &ANOTHER, &chain, &clock)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let req = LegReq {
                recipient: ANOTHER,
                ..req
            };
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, pays))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(ran.leg.token_accounts[1].owner, ANOTHER, "{what}");
            let received = ran.outcome.token_delta(&ran.leg.destination);
            assert_eq!(received, i128::from(pays), "{what}");
        }
    }
}

/// **Another wallet pays**: the fee and the token accounts are the payer's,
/// the swap's amounts the trader's, who has the lamports it had. And the
/// leg's own flags are enough, sent with nothing beside it.
#[test]
fn a_swap_costs_the_trader_its_amounts_only() {
    for (name, case, fresh) in recorded(CASES) {
        for (pool, input) in ways(&fresh, &case) {
            let what = format!("{name}: {input}, another payer");
            let amount = 1_000_000;
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
            let pays = quoted.unwrap().amount;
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
            let after = bench.account(&trader).unwrap().lamports;
            assert_eq!(after, lamports, "{what}: the trader's lamports");

            let alone = swap_alone(&mut fresh.clone(), &*pool, &req);
            let ran = alone.unwrap().ran();
            let ran = ran.unwrap_or_else(|why| panic!("{what}, alone: {why}"));
            let received = ran.outcome.token_delta(&ran.leg.destination);
            assert_eq!(received, i128::from(pays), "{what}, alone");
        }
    }
}

/// **What a route writes where a leg says its input goes**
/// (`amount_in_at`): the amount the program swaps, where an atom of the
/// input is a dollar's; else a number the program does not read, and the
/// swap is the one that was built.
#[test]
fn another_input_written_where_the_leg_says_is_read_or_is_not() {
    let (built_for, written) = (10_000_000u64, 3_333_333u64);
    for (name, case, fresh) in recorded(CASES) {
        for (pool, input) in ways(&fresh, &case) {
            let what = format!("{name}: {written} of {input} written over {built_for}");
            let of = |amount| {
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .unwrap()
                    .amount
            };
            let trades = match leaves(&*pool, &input) {
                true => built_for,
                false => written,
            };
            let mut bench = fresh.clone();
            let trader = bench.trader;
            let gives = dollar(&input);
            bench
                .fund(&trader, &input, &gives.token_program, built_for)
                .unwrap();
            let req = request(
                &bench,
                &*pool,
                &input,
                built_for,
                of(built_for),
                Mode::ExactIn,
            );
            let mut leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            let at = usize::from(leg.amount_in_at.unwrap());
            assert_eq!(leg.swap.data[at..at + 8], built_for.to_le_bytes(), "{what}");
            leg.swap.data[at..at + 8].copy_from_slice(&written.to_le_bytes());
            let outcome = bench
                .run(&leg)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let moved = [&leg.source, &leg.destination].map(|key| outcome.token_delta(key));
            assert_eq!(
                moved,
                [-i128::from(trades), i128::from(of(trades))],
                "{what}"
            );
        }
    }
}

/// **What stops a swap stops both**: a dollar off the program's list, one
/// that no longer lets the program in, a mint its issuer paused, an account
/// of M's frozen, and M's multiplier under what the dollar that earns last
/// counted.
#[test]
fn what_stops_a_swap_stops_both() {
    let mut stopped = 0;
    for (name, case, fresh) in recorded(CASES) {
        for (pool, input) in ways(&fresh, &case) {
            let pair = pool.pair();
            let dollars = [pair.base.mint, pair.quote.mint].map(|mint| dollar(&mint));
            let mut turned = vec![(M_ACCOUNT, 108, vec![2])];
            for of in dollars {
                turned.push((POOL, place(&fresh, &POOL, &of.program), vec![9; 32]));
                turned.push((of.global, place(&fresh, &of.global, &POOL), vec![9; 32]));
                turned.push((of.vault, 108, vec![2]));
                // The extension of 33 bytes after its type and length: who
                // may pause the mint, and whether it is.
                let mint = fresh.account(&of.mint).unwrap().data;
                if let Some(at) = mint.windows(4).position(|head| head == [26, 0, 33, 0]) {
                    turned.push((of.mint, at + 4 + 32, vec![1]));
                }
                if of.earns == Yield::Scaled {
                    // What M was worth when it was last counted, over what
                    // it is.
                    let at = place(&fresh, &of.global, &M) + 32 + 32 + 3 + 1 + 8;
                    turned.push((of.global, at, 2_000_000_000_000u64.to_le_bytes().to_vec()));
                }
            }
            for (key, at, bytes) in turned {
                let what = format!("{name}: {input}, byte {at} of {key}");
                let mut bench = fresh.clone();
                write(&mut bench, key, at, &bytes);
                let candidates = held_by(&MODULE, &case, &POOL);
                let place = candidates.iter().find(|candidate| {
                    let opened = MODULE.open(candidate, &fresh.chain()).unwrap();
                    opened.pair() == pair
                });
                let opened = MODULE.open(place.unwrap(), &bench.chain());
                let answer = opened
                    .and_then(|pool| {
                        quote(
                            &bench,
                            &*pool,
                            &input,
                            1_000_003,
                            Mode::ExactIn,
                            Walk::WIDEST,
                        )
                    })
                    .map(|quoted| quoted.amount);
                assert!(
                    matches!(answer, Err(Refusal::Inactive(_))),
                    "{what}: {answer:?}"
                );
                let req = request(&bench, &*pool, &input, 1_000_003, 1_000_003, Mode::ExactIn);
                let ran = swap(&mut bench, &*pool, &req).unwrap().ran();
                assert!(ran.is_err(), "{what}: the program ran it");
                stopped += 1;
            }
        }
    }
    println!("COUNT stopped {stopped}");
    assert_eq!(stopped, STOPPED, "states that stop a swap");
}

/// **The M that backs a dollar is the most of it a swap burns, to the last
/// atom of M**: with as much as a swap moves it runs, with one less both
/// refuse it.
#[test]
fn a_swap_moves_the_m_there_is_and_no_more() {
    for (name, case, fresh) in recorded(CASES) {
        for (pool, input) in ways(&fresh, &case) {
            let of = dollar(&input);
            let amount = 1_000_000_007;
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactOut, Walk::WIDEST);
            let costs = quoted.unwrap().amount;
            let req = request(&fresh, &*pool, &input, costs, amount, Mode::ExactOut);
            let mut bench = fresh.clone();
            let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
            let moved = u64::try_from(-ran.outcome.token_delta(&of.vault)).unwrap();
            for (m, runs) in [(moved, true), (moved - 1, false)] {
                let what = format!("{name}: {amount} for {input}, {m} of M");
                let mut bench = fresh.clone();
                write(&mut bench, of.vault, 64, &m.to_le_bytes());
                let of = (amount, Mode::ExactOut);
                let ran = agree(&bench, &case, &*pool, &input, of, &what);
                assert_eq!(ran.is_some(), runs, "{what}");
            }
        }
    }
}

/// **A part of what M earns that the issuer keeps** is not priced once M has
/// earned since it was last counted, and is nothing to a swap before.
#[test]
fn a_part_the_issuer_keeps_is_not_guessed() {
    for (name, case, mut fresh) in recorded(CASES) {
        let of = DOLLARS.iter().find(|of| of.earns == Yield::Scaled).unwrap();
        let at = place(&fresh, &of.global, &M) + 32 + 32 + 3 + 1;
        write(&mut fresh, of.global, at, &1_000u64.to_le_bytes());
        let now = index_of_m(&fresh.account(&M).unwrap().data).unwrap();
        write(&mut fresh, of.global, at + 8, &now.to_le_bytes());
        for (pool, input) in ways(&fresh, &case) {
            if pool.pair().base.mint != of.mint {
                continue;
            }
            let swap = (1_000_003, Mode::ExactIn);
            assert!(agree(&fresh, &case, &*pool, &input, swap, &name).is_some());
            let bench = earned(&fresh, 97);
            let answer = quote(
                &bench,
                &*pool,
                &input,
                1_000_003,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert!(matches!(answer, Err(Refusal::Unsupported(_))), "{answer:?}");
        }
    }
}

/// **The module registers beside the others**, and the program's account
/// and each dollar's are told for what they are by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_hylo_exchange::MODULE,
        &dad_venue_sanctum_infinity::MODULE,
    ])
    .unwrap();
    for (name, case, _) in recorded(CASES) {
        let dollars = DOLLARS.iter().map(|dollar| (dollar.global, Role::Other));
        for (key, role) in dollars.chain([(POOL, Role::Pool)]) {
            let account = &case.accounts[&key];
            let roles: Vec<(Address, Role)> = registry
                .roles(&account.owner, &account.data)
                .map(|(venue, role)| (venue.info().program, role))
                .collect();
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
        (6, 6),
        "builds the module names, builds the cases ran"
    );
}
