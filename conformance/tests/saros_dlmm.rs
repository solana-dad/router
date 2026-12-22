//! **Saros DLMM, proved on the recorded pairs.**
//!
//! Each recorded pair is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison. Both directions, exact-in and
//! exact-out, on pairs of steps 1 and 100, one with a hook, one whose mint
//! withholds a Token-2022 transfer fee and one of a pausable Token-2022
//! mint. Where the module has no number, the program refuses. The fee
//! follows the program through the volatility the clock leaves.

use std::sync::Arc;

use dad_conformance::bench::wallet;
use dad_conformance::proof::{
    holds, is_an_error_of, names, one_atom_short, quote, recorded, request, swap, unaccounted,
    with_input,
};
use dad_conformance::{Bench, Case};
use dad_venue::{check, Address, Candidate, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_saros_dlmm::accounts::{PairState, BIN_ARRAY_LEN};
use dad_venue_saros_dlmm::price::MAX_BINS;
use dad_venue_saros_dlmm::{program, MODULE};

const CASES: &str = "saros-dlmm-";

/// What the program fails a swap with when it pays less than the least
/// output asked.
const TOO_LITTLE_PAID: u32 = 6_004;
/// What it fails a swap with when it takes more than the most input asked.
const TOO_MUCH_TAKEN: u32 = 6_005;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(7);

/// The amounts a pair is asked for, each way.
const LADDER: [u64; 12] = [
    1,
    1_000,
    10_000,
    100_000,
    1_000_000,
    3_000_000,
    10_000_000,
    30_000_000,
    100_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
];

fn cases() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
}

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
    open_at(bench, pool_of(case))
}

fn open_at(bench: &Bench, key: Address) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The first amount of the ladder from a thousand atoms the pair prices
/// for `input`, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER[1..].iter().find_map(|amount| {
        quote(bench, pool, input, *amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (*amount, quoted.amount))
    })
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    use dad_conformance::bench::WALLETS;
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in cases() {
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
    assert_eq!((read, named), (34, 2752), "accounts read, accounts named");
}

/// The bins a swap traded in: the events the program logged by calling
/// itself.
fn events(ran: &dad_conformance::bench::Outcome) -> usize {
    ran.inner
        .iter()
        .filter(|(called, _)| *called == program::PROGRAM)
        .count()
}

/// **Each swap of `amount` of `input` in `mode`, run at its quote**: one
/// atom past the quote the program refuses, at the quote it pays it to the
/// atom, and its compute is declared with a fifth of margin. Where the
/// module has no number, the program refuses, or fills it in more bins
/// than the module prices (counted in `past`). `true` for a swap run.
#[allow(clippy::too_many_arguments)]
fn held_at_its_quote(
    what: &str,
    case: &Case,
    fresh: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
    short: &mut Vec<String>,
    past: &mut usize,
) -> bool {
    match quote(fresh, pool, input, amount, mode, Walk::WIDEST) {
        Ok(quoted) => {
            assert_eq!(quoted.fee_mint, *input, "{what}");
            let mut bench = fresh.clone();
            let (amount_in, amount_out, code) = match mode {
                Mode::ExactIn => (amount, quoted.amount, TOO_LITTLE_PAID),
                Mode::ExactOut => (quoted.amount, amount, TOO_MUCH_TAKEN),
            };
            let mut req = request(&bench, pool, input, amount_in, amount_out, mode);
            req.walk_steps = quoted.walk_steps;
            one_atom_short(&bench, pool, &req, code)
                .unwrap_or_else(|why| panic!("{what}: an atom past the quote: {why}"));
            let ran = swap(&mut bench, pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
            holds(&bench, case, pool, &req, &ran, (amount_in, amount_out))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let received = ran.outcome.token_delta(&ran.leg.destination);
            let paid = -ran.outcome.token_delta(&ran.leg.source);
            assert_eq!(
                (paid, received),
                (i128::from(amount_in), i128::from(amount_out)),
                "{what}: paid and received"
            );
            let units = ran.leg_units();
            if u64::from(ran.leg.compute_units) * 5 < units * 6 {
                short.push(format!(
                    "{what}: {} bins burnt {units} of the {} declared",
                    quoted.walk_steps.unwrap_or(0),
                    ran.leg.compute_units
                ));
            }
            true
        }
        Err(Refusal::NoDepth) => {
            let mut bench = fresh.clone();
            let req = match mode {
                Mode::ExactIn => request(&bench, pool, input, amount, 1, Mode::ExactIn),
                Mode::ExactOut => request(&bench, pool, input, 1 << 60, amount, Mode::ExactOut),
            };
            match swap(&mut bench, pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .outcome
            {
                Err(why) => assert!(
                    is_an_error_of(&why, &program::PROGRAM)
                        || why.contains(&format!("Program {} failed", program::PROGRAM)),
                    "{what}: not the program's own refusal: {why}"
                ),
                // The program fills a swap of more bins than the module
                // prices: one event a bin traded in.
                Ok(ran) => {
                    let bins = events(&ran);
                    assert!(
                        bins > MAX_BINS as usize,
                        "{what}: the module refuses and the program ran, in {bins} bins"
                    );
                    *past += 1;
                }
            }
            false
        }
        Err(other) => panic!("{what}: {other}"),
    }
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pair, with the input pinned and with the output
/// pinned. Where the module has no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut past) = ([0; 2], [0; 2], 0);
    let mut short: Vec<String> = Vec::new();
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for (m, mode) in [Mode::ExactIn, Mode::ExactOut].into_iter().enumerate() {
                for amount in LADDER {
                    let what = format!("{name}: {amount} of {input}, {mode:?}");
                    if held_at_its_quote(
                        &what, &case, &fresh, &*pool, &input, amount, mode, &mut short, &mut past,
                    ) {
                        ran_all[m] += 1;
                    } else {
                        refused[m] += 1;
                    }
                }
            }
        }
    }
    assert_eq!(short, Vec::<String>::new(), "swaps with no fifth of margin");
    assert_eq!(
        (ran_all, refused, past),
        ([77, 95], [91, 73], 1),
        "swaps to the atom, refused (exact-in, exact-out), filled by the program past the bins priced"
    );
}

/// **The fee follows the program through the volatility a clock leaves**:
/// each pair rewritten as a swap a few seconds before left it, its
/// reference some bins off the active one and its accumulator high, then
/// as the clock passes the filter and the decay periods. At each, both
/// ways and both modes, a swap pays the quote to the atom.
#[test]
fn the_variable_fee_follows_the_program_through_the_clock() {
    let (mut ran_all, mut past) = (0, 0);
    let mut short: Vec<String> = Vec::new();
    for (name, case, fresh) in cases() {
        let key = pool_of(&case);
        let mut bench = fresh.clone();
        let mut account = bench.account(&key).unwrap();
        let state = PairState::decode(&account.data).unwrap();
        let now = u64::try_from(fresh.clock().unix_timestamp).unwrap();
        let d = PairState::DYNAMIC_FEE_AT;
        account.data[d..d + 8].copy_from_slice(&(now - 2).to_le_bytes());
        let accumulator = state.fee.max_volatility_accumulator / 2;
        account.data[d + 8..d + 12].copy_from_slice(&accumulator.to_le_bytes());
        account.data[d + 12..d + 16].copy_from_slice(&(accumulator / 3).to_le_bytes());
        account.data[d + 16..d + 20].copy_from_slice(&(state.active_id + 3).to_le_bytes());
        bench.svm.set_account(key, account).unwrap();
        for wait in [
            0,
            u32::from(state.fee.filter_period),
            u32::from(state.fee.decay_period),
        ] {
            let mut bench = bench.clone();
            bench.advance(wait);
            let pool = open_at(&bench, key);
            let pair = pool.pair();
            for input in [pair.quote.mint, pair.base.mint] {
                let Some((amount, _)) = priced(&bench, &*pool, &input) else {
                    continue;
                };
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let size = match mode {
                        Mode::ExactIn => amount * 100,
                        Mode::ExactOut => amount,
                    };
                    let what = format!("{name}: {size} of {input}, {mode:?}, {wait} s on");
                    if held_at_its_quote(
                        &what, &case, &bench, &*pool, &input, size, mode, &mut short, &mut past,
                    ) {
                        ran_all += 1;
                    }
                }
            }
        }
    }
    assert_eq!(short, Vec::<String>::new(), "swaps with no fifth of margin");
    assert_eq!(
        (ran_all, past),
        (57, 0),
        "swaps to the atom, filled past the bins priced"
    );
}

/// Every bin of every array of the pair at `key` written to hold `each`
/// atoms of both sides.
fn every_bin(bench: &mut Bench, case: &Case, each: u64) {
    for key in case.accounts.keys() {
        let Some(mut account) = bench.account(key) else {
            continue;
        };
        if account.data.len() != BIN_ARRAY_LEN || account.owner != program::PROGRAM {
            continue;
        }
        for place in 0..256 {
            let at = 40 + place * 32 + 16;
            account.data[at..at + 8].copy_from_slice(&each.to_le_bytes());
            account.data[at + 8..at + 16].copy_from_slice(&each.to_le_bytes());
        }
        bench.svm.set_account(*key, account).unwrap();
    }
}

/// **A swap of the most bins the module prices runs, every bin trading**,
/// on every pair, both ways: the program's heap holds its events with a
/// margin. One bin more the module refuses; the program, on some pair
/// and way, runs out of heap a few bins further.
#[test]
fn a_swap_of_the_most_bins_priced_runs_with_every_bin_trading() {
    let (mut ran_all, mut out_of_heap) = (0, 0);
    let mut fewest = usize::MAX;
    for (name, case, fresh) in cases() {
        let key = pool_of(&case);
        let mut bench = fresh.clone();
        every_bin(&mut bench, &case, 1_000);
        let pool = open_at(&bench, key);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            // The output of the most bins, the last one in part.
            let want = 1_000 * u64::from(MAX_BINS) - 500;
            let quoted = quote(&bench, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(quoted.walk_steps, Some(MAX_BINS as u16), "{what}");
            let mut run = bench.clone();
            let mut req = request(&run, &*pool, &input, quoted.amount, want, Mode::ExactOut);
            req.walk_steps = quoted.walk_steps;
            let ran = swap(&mut run, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&run, &case, &*pool, &req, &ran, (quoted.amount, want))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                events(&ran.outcome),
                MAX_BINS as usize,
                "{what}: bins traded"
            );
            ran_all += 1;
            let one_more = want + 1_000;
            assert_eq!(
                quote(
                    &bench,
                    &*pool,
                    &input,
                    one_more,
                    Mode::ExactOut,
                    Walk::WIDEST
                ),
                Err(Refusal::NoDepth),
                "{what}: a bin more"
            );
            // Where the program's heap ends, bin by bin.
            for bins in MAX_BINS + 1..40 {
                let mut run = bench.clone();
                let mut req = request(
                    &run,
                    &*pool,
                    &input,
                    1 << 50,
                    1_000 * u64::from(bins) - 500,
                    Mode::ExactOut,
                );
                req.walk_steps = Some(bins as u16);
                if let Err(why) = swap(&mut run, &*pool, &req).unwrap().outcome {
                    assert!(
                        why.contains("SBF program panicked"),
                        "{what}: {bins} bins: {why}"
                    );
                    fewest = fewest.min(bins as usize);
                    out_of_heap += 1;
                    break;
                }
            }
        }
    }
    assert_eq!(
        (ran_all, out_of_heap, fewest),
        (14, 14, 29),
        "swaps of the most bins, ways out of heap under 40 bins, the fewest bins out of heap"
    );
}

/// **A leg for another wallet pays that wallet**, each way.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_all = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(
                MODULE.info().pays_another_wallet(&pair, &input),
                "{name}: {input}"
            );
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let what = format!("{name}: {input} for another wallet");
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
    assert_eq!(paid_all, 11, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in cases() {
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
    assert_eq!(ran_all, 11, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut ran_all = 0;
    for (name, case, fresh) in cases() {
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
                "{what}: received"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 8, "legs run with another input");
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// declares them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in cases() {
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
            cases_ran.insert((*program, build.sha256, build.deployed_slot));
        }
        let ran = case
            .programs
            .get(&info.program)
            .unwrap_or_else(|| panic!("{name}: the venue's program is not in the case"));
        assert!(
            info.proved.iter().any(|build| build.program == info.program
                && build.sha256 == ran.sha256
                && build.deployed_slot == ran.deployed_slot),
            "{name}: deployed at {} with SHA-256 {} is not in the module's `proved`",
            ran.deployed_slot,
            ran.sha256_hex()
        );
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
    assert_eq!(images, 42, "images held to the chain's");
    for build in info.proved {
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
}

/// **What each recorded pool says before it is opened** holds against
/// the pool opened from it, and the spot answer against its quotes, on
/// every case.
#[test]
fn the_bytes_and_the_spot_answer_hold_on_every_case() {
    let mut held = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let chain = fresh.chain();
        let clock = fresh.clock();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        held += 1;
    }
    assert_eq!(held, 7, "cases held");
}
