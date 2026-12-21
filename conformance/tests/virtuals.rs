//! **The Virtuals module against its program.**
//!
//! Every recorded curve (the deepest, one whose vaults the program searches
//! longest for, a thin one, one that never launched and one that moved to
//! its pool) is opened by the module from the bench's accounts. The module
//! quotes, builds, and the program runs what it built with a slippage of
//! zero: a buy by what it receives, a sale by what it gives. A limit one
//! atom tighter than what the program moves reverts.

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
use dad_venue_virtuals::accounts::CurveState;
use dad_venue_virtuals::program::PROGRAM;
use dad_venue_virtuals::MODULE;

const CASES: &str = "virtuals-";

/// The program's own error for a trade past its limit (`SlippageExceeded`).
const PAST_THE_LIMIT: u32 = 6_008;

/// The coins a curve is asked to trade, each way: from an atom to more than
/// there are.
const LADDER: [u64; 9] = [
    1,
    1_000,
    1_000_003,
    1_000_000_007,
    100_000_000_003,
    1_000_000_000_000,
    100_000_000_000_000,
    400_000_000_000_000,
    100_000_000_000_000_000,
];

/// The amount the program pins: what a buy receives, what a sale gives.
fn pinned(buy: bool) -> Mode {
    if buy {
        Mode::ExactOut
    } else {
        Mode::ExactIn
    }
}

/// The curve of a case: the one account of it that is one.
fn pool_of(case: &Case) -> Address {
    let info = MODULE.info();
    let mut pools = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| *key);
    let pool = pools.next().expect("a case with no curve");
    assert_eq!(pools.next(), None, "a case with two curves");
    pool
}

fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The cases of a curve that trades.
fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(_, case, _)| {
            MODULE.trading(Role::Pool, &case.accounts[&pool_of(case)].data) == Some(true)
        })
        .collect()
}

/// The request of `coins` at `other`, what the module quoted for them.
fn asked(bench: &Bench, pool: &dyn Pool, buy: bool, coins: u64, other: u64) -> LegReq {
    let pair = pool.pair();
    let (input, given, received) = if buy {
        (pair.quote.mint, other, coins)
    } else {
        (pair.base.mint, coins, other)
    };
    request(bench, pool, &input, given, received, pinned(buy))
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
        let pair = pool.pair();
        for (input, buy) in [(pair.quote.mint, true), (pair.base.mint, false)] {
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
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
    assert_eq!((read, named), (12, 816), "accounts read, accounts named");
}

/// **A swap moves what the module quoted, to the atom**, each way and at
/// every size, on every curve, and a limit an atom tighter is refused by
/// the program. Where the module has no number, the program refuses the
/// swap.
#[test]
fn a_swap_moves_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut graduated) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for coins in LADDER {
            for buy in [true, false] {
                let input = if buy { pair.quote.mint } else { pair.base.mint };
                let what = format!("{name}: {coins} coins, buy {buy}");
                let mut bench = fresh.clone();
                let quoted = quote(&fresh, &*pool, &input, coins, pinned(buy), Walk::WIDEST);
                let quoted = match quoted {
                    Ok(quoted) => quoted,
                    Err(Refusal::NoDepth) => {
                        let any = if buy { u64::MAX / 4 } else { 0 };
                        let req = asked(&bench, &*pool, buy, coins, any);
                        let sent = swap(&mut bench, &*pool, &req).unwrap();
                        assert!(sent.ran().is_err(), "{what}: the program ran it");
                        refused += 1;
                        continue;
                    }
                    Err(refusal) => panic!("{what}: {refusal}"),
                };
                let req = asked(&bench, &*pool, buy, coins, quoted.amount);
                one_atom_short(&fresh, &*pool, &req, PAST_THE_LIMIT)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
                holds(
                    &bench,
                    &case,
                    &*pool,
                    &req,
                    &ran,
                    (req.amount_in, req.amount_out),
                )
                .unwrap_or_else(|why| panic!("{what}: {why}"));
                println!(
                    "ROW {name} {} {coins} {} {}",
                    if buy { "buy" } else { "sell" },
                    quoted.amount,
                    quoted.fee_amount
                );
                ran_all += 1;
                // The buy that leaves the last of its coins stops the curve,
                // by its account and by the module's word.
                let after = CurveState::decode(&bench.account(&pool.key()).unwrap().data).unwrap();
                let left = pool.reads(&input, Walk::WIDEST, &bench.chain())[0];
                let left =
                    dad_token::account::balance(&bench.chain(), &left).expect("the curve's coins");
                let stops = buy && left <= after.graduates_at;
                graduated += u32::from(stops);
                assert_eq!(after.trades(), !stops, "{what}");
                trades_by_its_bytes(&MODULE, &bench, &*open(&bench, &case), !stops, &what)
                    .unwrap_or_else(|why| panic!("{why}"));
            }
        }
    }
    assert_eq!(
        (ran_all, refused, graduated),
        (40, 14, 1),
        "swaps run, refused by both, buys that graduated a curve"
    );
}

/// **What the program cannot do is said, and no leg is built for it**: an
/// input pinned on a buy, an output on a sale, another wallet paid. A leg
/// for another payer runs.
#[test]
fn what_the_program_cannot_do_has_no_leg() {
    let mut paying = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let (chain, clock) = (fresh.chain(), fresh.clock());
        let another = dad_conformance::bench::wallet(WALLETS - 1);
        for buy in [true, false] {
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            let other = if buy { Mode::ExactIn } else { Mode::ExactOut };
            assert!(matches!(
                quote(&fresh, &*pool, &input, 1_000_000, other, Walk::WIDEST),
                Err(Refusal::Unsupported(_))
            ));
            let req = asked(&fresh, &*pool, buy, 1_000_000_000, 1_000_000_000);
            assert!(pool
                .leg(&LegReq { mode: other, ..req }, &chain, &clock)
                .is_err());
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
            let q = quote(
                &bench,
                &*pool,
                &input,
                1_000_000_000,
                pinned(buy),
                Walk::WIDEST,
            )
            .unwrap();
            let req = asked(&bench, &*pool, buy, 1_000_000_000, q.amount);
            let ran = swap_alone(&mut bench, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{name}, buy {buy}: {why}"));
            holds(
                &bench,
                &case,
                &*pool,
                &req,
                &ran,
                (req.amount_in, req.amount_out),
            )
            .unwrap_or_else(|why| panic!("{name}, buy {buy}: {why}"));
            paying += 1;
        }
    }
    assert_eq!(paying, 6);
}

/// **A sale's input is where its leg says**: another amount written at
/// `amount_in_at` is the amount sold, and its quote is what the program
/// pays; a minimum of zero is the request's, which the program takes. A
/// buy's leg names no place.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_sold() {
    let mut moved = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let sold = pool.pair().base.mint;
        let other = 1_000_000_007;
        let then = quote(&fresh, &*pool, &sold, other, Mode::ExactIn, Walk::WIDEST).unwrap();
        let mut bench = fresh.clone();
        let req = asked(&bench, &*pool, false, 500_000_000, 0);
        let ran = with_input(&mut bench, &*pool, &req, other)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let req = LegReq {
            amount_in: other,
            ..req
        };
        holds(&bench, &case, &*pool, &req, &ran, (other, then.amount))
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let buy = asked(&fresh, &*pool, true, 1_000_000_000, 1_000_000_000);
        let leg = pool.leg(&buy, &fresh.chain(), &fresh.clock()).unwrap();
        assert_eq!(leg.amount_in_at, None);
        moved += 1;
    }
    assert_eq!(moved, 3);
}

/// **A trade burns no more than its leg declares, whoever trades**, and
/// what is declared over it is bounded: the searches the program makes for
/// a curve's vaults are counted, and so is a buy that graduates it.
#[test]
fn a_trade_burns_what_its_leg_declares_for_every_wallet() {
    let (mut ran_all, mut least, mut most) = (0, u64::MAX, 0);
    let mut declared_all = std::collections::BTreeSet::new();
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, coins) in [
            (true, 2_000),
            (true, 1_000_000_000_003),
            (true, 400_000_000_000_000),
            (false, 1_000),
            (false, 1_000_000_000_003),
        ] {
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            for who in 0..WALLETS {
                let mut bench = fresh.as_wallet(who);
                let q = quote(&bench, &*pool, &input, coins, pinned(buy), Walk::WIDEST);
                let Ok(q) = q else {
                    continue;
                };
                let req = asked(&bench, &*pool, buy, coins, q.amount);
                let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
                let (declared, burnt) = (u64::from(ran.leg.compute_units), ran.leg_units());
                let spare = declared.checked_sub(burnt).unwrap_or_else(|| {
                    panic!("{name}: wallet {who}, buy {buy}: {burnt} of {declared}");
                });
                declared_all.insert(declared);
                (least, most) = (least.min(spare), most.max(spare));
                ran_all += 1;
            }
        }
    }
    println!("spare: {least} to {most}, declared {declared_all:?}");
    assert!(most <= 500, "{most} units declared and not burnt");
    assert_eq!(ran_all, 112);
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

/// **What each recorded curve says before it is opened** holds against the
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

/// **A curve that never launched, and one that moved to its pool, are
/// `inactive`** both ways, and no leg is built on them.
#[test]
fn a_curve_that_does_not_trade_is_inactive() {
    let mut held = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        if MODULE.trading(Role::Pool, &case.accounts[&pool_of(&case)].data) == Some(true) {
            continue;
        }
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, buy) in [(pair.quote.mint, true), (pair.base.mint, false)] {
            let q = quote(&fresh, &*pool, &input, 1_000_000, pinned(buy), Walk::WIDEST);
            assert!(matches!(q, Err(Refusal::Inactive(_))), "{name}");
            let req = asked(&fresh, &*pool, buy, 1_000_000, 1_000_000);
            assert!(pool.leg(&req, &fresh.chain(), &fresh.clock()).is_err());
        }
        held.push(name);
    }
    assert_eq!(held, ["virtuals-moved", "virtuals-unlaunched"]);
}
