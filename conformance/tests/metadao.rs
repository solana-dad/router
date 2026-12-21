//! **The MetaDAO module against its program.**
//!
//! Every recorded pool (a deep one, one whose vaults the program searches
//! longest for, one whose DAO is deciding a proposal, a thin one and an
//! empty one) is opened by the module from the bench's accounts. The module
//! quotes, builds, and the program runs what it built with a slippage of
//! zero. A minimum one atom over what the program pays reverts. The
//! proposal's markets are also written at other prices than recorded, so
//! that the program tries for its gain from once to a hundred times.

use std::sync::Arc;

use dad_conformance::bench::WALLETS;
use dad_conformance::proof::{
    holds, names, one_atom_short, quote, recorded, request, swap, swap_alone, trades_by_its_bytes,
    unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_metadao::accounts::Dao;
use dad_venue_metadao::program::PROGRAM;
use dad_venue_metadao::MODULE;

const CASES: &str = "metadao-";

/// The error of the program's comparison of the output and the minimum
/// (`RequireGteViolated`).
const PAST_THE_LIMIT: u32 = 2_506;

/// What a pool is asked to swap, each way: from an atom to more than it can
/// count.
const LADDER: [u64; 9] = [
    1,
    1_000,
    100_003,
    10_000_019,
    1_000_000_007,
    100_000_000_003,
    10_000_000_000_000,
    1_000_000_000_000_000,
    u64::MAX,
];

/// The pool of a case: the one DAO of it.
fn pool_of(case: &Case) -> Address {
    let info = MODULE.info();
    let mut pools = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| *key);
    let pool = pools.next().expect("a case with no DAO");
    assert_eq!(pools.next(), None, "a case with two DAOs");
    pool
}

fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The cases of a pool that holds something.
fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(_, case, _)| dao(&case.accounts[&pool_of(case)].data).markets.stand())
        .collect()
}

fn dao(data: &[u8]) -> Dao {
    Dao::decode(data).unwrap()
}

/// The request of `amount` that was quoted `pays`.
fn asked(bench: &Bench, pool: &dyn Pool, buy: bool, amount: u64, pays: u64) -> LegReq {
    request(bench, pool, &input(pool, buy), amount, pays, Mode::ExactIn)
}

fn input(pool: &dyn Pool, buy: bool) -> Address {
    let pair = pool.pair();
    if buy {
        pair.quote.mint
    } else {
        pair.base.mint
    }
}

/// `fresh` with the reserves of the proposal's two markets, the pass one
/// first, at `prices` ten-thousandths of the spot one's price.
fn priced(fresh: &Bench, case: &Case, prices: [u64; 2]) -> Bench {
    let mut bench = fresh.clone();
    let key = pool_of(case);
    let mut account = bench.account(&key).unwrap();
    let spot = dao(&account.data).markets.spot;
    for (at, price) in [(241, prices[0]), (373, prices[1])] {
        let quote = u128::from(spot.quote) * u128::from(price) / 10_000;
        let quote = u64::try_from(quote).unwrap();
        account.data[at..at + 8].copy_from_slice(&quote.to_le_bytes());
        account.data[at + 8..at + 16].copy_from_slice(&spot.base.to_le_bytes());
    }
    bench.svm.set_account(key, account).unwrap();
    bench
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
        for buy in [true, false] {
            let reads = pool.reads(&input(&*pool, buy), Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{name}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = asked(&bench, &*pool, buy, 1_000_000, 1_000_000);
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
    assert_eq!((read, named), (0, 1_024), "accounts read, accounts named");
}

/// One swap of `amount`, by the module and by the program: `None` where
/// neither has it, or what it paid.
fn both(fresh: &Bench, case: &Case, buy: bool, amount: u64, what: &str) -> Option<u64> {
    let pool = open(fresh, case);
    let mut bench = fresh.clone();
    let input = input(&*pool, buy);
    let quoted = match quote(fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
        Ok(quoted) => quoted,
        Err(Refusal::NoDepth) => {
            // The program fills a swap that pays nothing, for nothing.
            let req = asked(&bench, &*pool, buy, amount, 1);
            let sent = swap(&mut bench, &*pool, &req).unwrap();
            assert!(sent.ran().is_err(), "{what}: the program ran it");
            return None;
        }
        Err(refusal) => panic!("{what}: {refusal}"),
    };
    let req = asked(&bench, &*pool, buy, amount, quoted.amount);
    one_atom_short(fresh, &*pool, &req, PAST_THE_LIMIT)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let ran = swap(&mut bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    let moved = (req.amount_in, req.amount_out);
    holds(&bench, case, &*pool, &req, &ran, moved).unwrap_or_else(|why| panic!("{what}: {why}"));
    trades_by_its_bytes(&MODULE, &bench, &*open(&bench, case), true, what)
        .unwrap_or_else(|why| panic!("{why}"));
    Some(quoted.amount)
}

/// **A swap moves what the module quoted, to the atom**, each way and at
/// every size, on every pool, and a minimum an atom higher is refused by
/// the program. Where the module has no number, the program does not pay an
/// atom.
#[test]
fn a_swap_moves_what_the_module_quoted_to_the_atom() {
    let (mut ran, mut refused) = (0, 0);
    for (name, case, fresh) in trading() {
        for amount in LADDER {
            for buy in [true, false] {
                let what = format!("{name}: {amount}, buy {buy}");
                match both(&fresh, &case, buy, amount, &what) {
                    Some(paid) => {
                        println!("ROW {name} {buy} {amount} {paid}");
                        ran += 1;
                    }
                    None => refused += 1,
                }
            }
        }
    }
    assert_eq!((ran, refused), (60, 12), "swaps run, refused by both");
}

/// **What a proposal's markets add to a swap is what the program adds, at
/// any price of theirs**: over and under the spot market's, together and
/// apart, the program tries from once to a hundred times, the module as
/// often, and both pay the same; a leg declares what the tries burn.
#[test]
fn a_proposals_markets_add_what_the_program_adds() {
    let (mut ran_all, mut gained, mut least) = (0, 0, u64::MAX);
    let mut tries = std::collections::BTreeSet::new();
    let (_, case, fresh) = trading()
        .into_iter()
        .find(|(name, _, _)| name == "metadao-proposal")
        .unwrap();
    for prices in [
        [10_000, 10_000],
        [10_100, 10_100],
        [9_900, 9_900],
        [10_500, 9_500],
        [9_500, 10_500],
        [10_300, 10_200],
        [9_800, 9_900],
        [15_000, 16_000],
        [16_000, 15_000],
        [6_000, 5_000],
        [5_000, 6_000],
    ] {
        let bench = priced(&fresh, &case, prices);
        let markets = dao(&bench.account(&pool_of(&case)).unwrap().data).markets;
        for part in [100_000u64, 1_000, 50, 5, 1] {
            for buy in [true, false] {
                let all = if buy {
                    markets.spot.quote
                } else {
                    markets.spot.base
                };
                let amount = all / part + 1;
                let what = format!("{prices:?}: {amount}, buy {buy}");
                both(&bench, &case, buy, amount, &what).expect("a swap that pays");
                let swap_ = markets.swap(amount, buy).unwrap();
                tries.insert(swap_.tries);
                gained += u32::from(swap_.gain > 0);
                let pool = open(&bench, &case);
                let req = asked(&bench, &*pool, buy, amount, swap_.pays);
                let ran = swap(&mut bench.clone(), &*pool, &req)
                    .unwrap()
                    .ran()
                    .unwrap();
                let (declared, burnt) = (u64::from(ran.leg.compute_units), ran.leg_units());
                println!(
                    "UNITS {what}: {} tries, logged {}: {burnt} of {declared}",
                    swap_.tries, swap_.logs
                );
                least = least.min(declared.checked_sub(burnt).unwrap_or_else(|| {
                    panic!("{what}: {burnt} of {declared}, {} tries", swap_.tries)
                }));
                ran_all += 1;
            }
        }
    }
    println!("spare: {least} at least; tries {tries:?}");
    assert!(tries.contains(&1) && tries.contains(&100));
    assert_eq!((ran_all, gained), (110, 72));
}

/// **What the program cannot do is said, and no leg is built for it**: a
/// pinned output, another wallet paid. A leg for another payer runs.
#[test]
fn what_the_program_cannot_do_has_no_leg() {
    let mut paying = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let (chain, clock) = (fresh.chain(), fresh.clock());
        let another = dad_conformance::bench::wallet(WALLETS - 1);
        for buy in [true, false] {
            let what = format!("{name}, buy {buy}");
            let input = input(&*pool, buy);
            assert!(!pool.quotes_exact_out(&input));
            assert!(matches!(
                quote(
                    &fresh,
                    &*pool,
                    &input,
                    1_000_000,
                    Mode::ExactOut,
                    Walk::WIDEST
                ),
                Err(Refusal::Unsupported(_))
            ));
            let req = asked(&fresh, &*pool, buy, 1_000_000, 1_000_000);
            let pinned = LegReq {
                mode: Mode::ExactOut,
                ..req
            };
            assert!(matches!(
                pool.leg(&pinned, &chain, &clock),
                Err(Decline::ExactOutShape(_))
            ));
            let to = LegReq {
                recipient: another,
                ..req
            };
            assert!(matches!(
                pool.leg(&to, &chain, &clock),
                Err(Decline::Recipient(_))
            ));
            let mut bench = fresh.clone();
            bench.payer = another;
            let amount = 1_000_000;
            // A pool too thin to pay this amount anything.
            let Ok(q) = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) else {
                continue;
            };
            let req = asked(&bench, &*pool, buy, amount, q.amount);
            let ran = swap_alone(&mut bench, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, q.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            paying += 1;
        }
    }
    assert_eq!(paying, 7);
}

/// **The input is where a leg says**: another amount written at
/// `amount_in_at` is the amount swapped, and its quote is what the program
/// pays; a minimum of zero is the request's, which the program takes.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_swapped() {
    let mut moved = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        for buy in [true, false] {
            let what = format!("{name}, buy {buy}");
            let (input, other) = (input(&*pool, buy), 10_000_019);
            let then = quote(&fresh, &*pool, &input, other, Mode::ExactIn, Walk::WIDEST).unwrap();
            let mut bench = fresh.clone();
            let req = asked(&bench, &*pool, buy, 5_000_000, 0);
            let ran = with_input(&mut bench, &*pool, &req, other)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let req = LegReq {
                amount_in: other,
                ..req
            };
            holds(&bench, &case, &*pool, &req, &ran, (other, then.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            moved += 1;
        }
    }
    assert_eq!(moved, 8);
}

/// **A swap burns no more than its leg declares, whoever trades**, and with
/// no proposal decided what is declared over it is bounded: the searches the
/// program makes for the pool's vaults are counted.
#[test]
fn a_swap_burns_what_its_leg_declares_for_every_wallet() {
    let (mut ran_all, mut least, mut most) = (0, u64::MAX, 0);
    let mut declared_all = std::collections::BTreeSet::new();
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let alone = dao(&case.accounts[&pool_of(&case)].data)
            .markets
            .conditional
            .is_none();
        for (buy, amount) in [true, false]
            .into_iter()
            .flat_map(|buy| [10_000, 1_000_000_007, 1_000_000_000_003].map(|a| (buy, a)))
        {
            let input = input(&*pool, buy);
            for who in 0..WALLETS {
                let mut bench = fresh.as_wallet(who);
                let q = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
                let Ok(q) = q else {
                    continue;
                };
                let req = asked(&bench, &*pool, buy, amount, q.amount);
                let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
                let (declared, burnt) = (u64::from(ran.leg.compute_units), ran.leg_units());
                let spare = declared.checked_sub(burnt).unwrap_or_else(|| {
                    panic!("{name}: wallet {who}, buy {buy}: {burnt} of {declared}");
                });
                declared_all.insert(declared);
                least = least.min(spare);
                if alone {
                    most = most.max(spare);
                }
                ran_all += 1;
            }
        }
    }
    println!("spare: {least} to {most}, declared {declared_all:?}");
    assert!(most <= 2_500, "{most} units declared and not burnt");
    assert_eq!(ran_all, 176);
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
    assert_eq!(images, 20, "images held to the chain's");
    assert_eq!((info.proved.len(), cases_ran.len()), (1, 1));
}

/// **What each recorded DAO says before it is opened** holds against the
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
        held += 1;
    }
    assert_eq!(held, 5, "cases held");
}

/// **A DAO that holds no liquidity has no price**, and the program swaps
/// nothing on it.
#[test]
fn an_empty_pool_swaps_nothing() {
    let (_, case, fresh) = recorded(CASES)
        .into_iter()
        .find(|(name, _, _)| name == "metadao-empty")
        .unwrap();
    let pool = open(&fresh, &case);
    for buy in [true, false] {
        let input = input(&*pool, buy);
        let q = quote(
            &fresh,
            &*pool,
            &input,
            1_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        );
        assert!(matches!(q, Err(Refusal::NoDepth)));
        let req = asked(&fresh, &*pool, buy, 1_000_000, 0);
        let sent = swap(&mut fresh.clone(), &*pool, &req).unwrap();
        assert!(sent.ran().is_err(), "the program ran it");
    }
}
