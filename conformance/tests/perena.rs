//! **The Perena module against Perena's Numeraire program.**
//!
//! Every pool that trades (USDC against USDG, FDUSD, MOVEUSD, wM and AUSD,
//! and the three pairs of USDC, USDT and PYUSD) is opened by the module from
//! the bench's accounts. The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison; the same of an output pinned.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::pairs::held_by;
use dad_conformance::proof::{
    holds, is_the_venues, names, one_atom_short, programs_dir, quote, recorded, request, sealed,
    swap, unaccounted, venue_refuses, with_input,
};
use dad_conformance::prove::{executable, trades, unhex, upgrade, Tally};
use dad_conformance::route::{counted, step, with_loaded_limit, Ask, Market, SWAP_CASE};
use dad_conformance::rpc::UPGRADEABLE_LOADER;
use dad_conformance::{Bench, Case};
use dad_tx::budget::{LOADED_BYTES_HEADROOM, UNKNOWN_ACCOUNT_BYTES};
use dad_venue::{check, Address, Image, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_perena::accounts::PoolState;
use dad_venue_perena::{program, MODULE};

// COUNTS

const SLIPPAGE_CODE: u32 = 6018;
const READ_NAMED: (usize, usize) = (26, 2304);
const RAN_REFUSED: (usize, usize) = (54, 74);
const ANOTHER_WALLET: usize = 15;
const WRITTEN: (usize, usize) = (12, 4);
const IMAGES: usize = 24;
const PINNED: (usize, usize) = (101, 59);

/// The program's own error for an input over its maximum.
const EXCEEDED_INPUT: u32 = 6017;

const CASES: &str = "perena-";

/// The program's own error for a paused pool, `FunctionPaused`.
const PAUSED: u32 = 6009;

/// The program's own errors for a swap the module has no price for:
/// `OutputTooSmall`, `InsufficientLiquidity`, and 6024, of its arithmetic.
const NO_PRICE: [u32; 3] = [SLIPPAGE_CODE, 6013, 6024];

/// How many of [`RAN_REFUSED`] and [`PINNED`] the program refused, by error.
const REFUSED_WITH: [(u32, usize); 3] = [(6013, 50), (6018, 16), (6024, 8)];
const PINNED_REFUSED_WITH: [(u32, usize); 1] = [(6024, 59)];

/// **A build of the program, as the chain recorded it**: every field is
/// held exactly, on every case that names it.
struct Build {
    sha256: &'static str,
    deployed_slot: u64,
    /// The length of its program-data account.
    image: u32,
    /// The length of its executable.
    len: usize,
}

const BEFORE: Build = Build {
    sha256: "177325c4ccc46e85c4584a10d6c7a7d15fd83d9f5949bbe554e45570227e8775",
    deployed_slot: 486_673_403,
    image: 1_116_136,
    len: 1_096_808,
};

const NOW: Build = Build {
    sha256: "ccdc8e3a922f565330c5e5f3e2f5bd36646e41acc18dfae8dd5cc7c1f7584a07",
    deployed_slot: 487_033_613,
    image: 889_213,
    len: 889_168,
};

// COUNTS of the build deployed at slot 487,033,613.

/// On the pools as recorded while they traded.
const TRADED: (usize, usize) = (54, 74);
const TRADED_WITH: [(u32, usize); 3] = [(6013, 50), (6018, 16), (6024, 8)];
const TRADED_PINNED: (usize, usize) = (101, 59);
const TRADED_PINNED_WITH: [(u32, usize); 1] = [(6024, 59)];
/// On the one pool that traded when the chain ran it.
const LIVE: (usize, usize) = (2, 14);
const LIVE_WITH: [(u32, usize); 3] = [(6013, 4), (6018, 2), (6024, 8)];
const LIVE_PINNED: (usize, usize) = (8, 12);
const LIVE_PINNED_WITH: [(u32, usize); 1] = [(6024, 12)];
/// Swaps of the pools recorded paused.
const LIVE_PAUSED: usize = 28;
const LIVE_IMAGES: usize = 24;
/// Cases, pairs, trades sent on both builds, refused alike by both.
const DIFFERENTIAL: (usize, usize, usize, usize) = (6, 8, 232, 0);
const BUDGETS: usize = 17;

/// The program's own error for an output under its minimum.
const EXCEEDED_SLIPPAGE: u32 = SLIPPAGE_CODE;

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

/// Every pair of the pool of every case, opened from a bench of its own.
fn pools() -> Vec<Opened> {
    opened(recorded(CASES))
}

/// A pair of a case's pool, on a bench of its own.
type Opened = (String, Case, Bench, Arc<dyn Pool>);

/// The cases recorded again on the chain that runs [`NOW`], as it was.
fn live() -> Vec<(String, Case, Bench)> {
    sealed("live-cases", include_str!("../live-evidence.txt"), CASES)
}

/// **The pools as recorded while they traded**, `build` deployed in the
/// program's place: no byte of a pool is written, and none is paused.
fn traded_on(build: &Build) -> Vec<(String, Case, Bench)> {
    let code = executable(&programs_dir(), &unhex(build.sha256).unwrap()).unwrap();
    assert_eq!(code.len(), build.len);
    sealed(
        "trading-cases",
        include_str!("../trading-evidence.txt"),
        CASES,
    )
    .into_iter()
    .map(|(name, case, bench)| {
        assert!(!is_paused(&case), "{name}");
        let bench = upgrade(&bench, &case, &program::PROGRAM, &code).unwrap();
        (name, case, bench)
    })
    .collect()
}

/// Whether the case's pool is paused, by the byte recorded.
fn is_paused(case: &Case) -> bool {
    case.accounts[&pool_of(case)].data[PoolState::STATUS_AT] & 1 != 0
}

fn opened(cases: Vec<(String, Case, Bench)>) -> Vec<Opened> {
    let mut all = Vec::new();
    for (name, case, fresh) in cases {
        for candidate in held_by(&MODULE, &case, &pool_of(&case)) {
            let pool = MODULE
                .open(&candidate, &fresh.chain())
                .unwrap_or_else(|refusal| panic!("{name}: {candidate:?}: {refusal}"));
            all.push((name.clone(), case.clone(), fresh.clone(), pool));
        }
    }
    all
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh, pool) in pools() {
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
    pays_to_the_atom(pools(), RAN_REFUSED, &REFUSED_WITH);
}

fn pays_to_the_atom(pools: Vec<Opened>, expected: (usize, usize), errors: &[(u32, usize)]) {
    let (mut ran_all, mut refused) = (0, 0);
    let mut why_not = BTreeMap::new();
    let (mut least, mut most) = (u64::MAX, 0);
    // The swaps that burnt more than a fifth under what their leg
    // declares, and those that burnt more than it: none.
    let mut short = Vec::new();
    for (name, case, fresh, pool) in pools {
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
                        let why = why.unwrap();
                        println!("{what}: refused by both: {why}");
                        *why_not.entry(own_error(&what, &why)).or_insert(0) += 1;
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!(
        "COUNT a swap burnt {least} to {most} compute units; ran {ran_all}, refused {refused}: \
         {why_not:?}"
    );
    assert_eq!(
        short,
        Vec::<String>::new(),
        "swaps whose declaration is off"
    );
    assert_eq!(
        (ran_all, refused),
        expected,
        "swaps to the atom, refused by both"
    );
    assert_eq!(
        why_not,
        errors.iter().copied().collect(),
        "the program's errors"
    );
}

/// Which of [`NO_PRICE`] `why` is, the program's own; anything else fails.
fn own_error(what: &str, why: &str) -> u32 {
    NO_PRICE
        .into_iter()
        .find(|code| is_the_venues(why, &program::PROGRAM, *code))
        .unwrap_or_else(|| panic!("{what}: {why}"))
}

/// **The new build pays what the module quotes on pools that traded**, to
/// the atom, input pinned and output pinned, from the states of six
/// pools recorded before any was paused; the build before it does the
/// same from the same states, and every trade leaves every account alike.
#[test]
fn both_builds_pay_the_quote_on_pools_recorded_while_they_traded() {
    for build in [&BEFORE, &NOW] {
        pays_to_the_atom(opened(traded_on(build)), TRADED, &TRADED_WITH);
        takes_to_the_atom(opened(traded_on(build)), TRADED_PINNED, &TRADED_PINNED_WITH);
    }
    let mut tally = Tally::default();
    for ((name, case, before), (_, _, now)) in traded_on(&BEFORE).into_iter().zip(traded_on(&NOW)) {
        trades(&MODULE, &name, &case, &before, &now, 1, &mut tally);
    }
    println!("COUNT differential {tally:?}");
    assert_eq!((tally.differences, tally.differing), (0, Vec::new()));
    assert_eq!(
        (tally.cases, tally.pools, tally.trades, tally.refused),
        DIFFERENTIAL,
        "cases, pairs, trades sent on both, refused alike by both"
    );
}

/// **On the chain that runs the new build**, the one pool that trades pays
/// what the module quotes, to the atom, both ways pinned.
#[test]
fn the_pool_that_trades_on_the_new_build_pays_its_quote() {
    let trading = || {
        let mut cases = live();
        cases.retain(|(_, case, _)| !is_paused(case));
        assert_eq!(cases.len(), 1, "pools recorded trading");
        opened(cases)
    };
    pays_to_the_atom(trading(), LIVE, &LIVE_WITH);
    takes_to_the_atom(trading(), LIVE_PINNED, &LIVE_PINNED_WITH);
}

/// **A pool the chain recorded paused trades for neither, for that reason
/// alone, and nothing moves**: these are refusals, and no swap. The
/// module answers `inactive` and builds no leg; the swap it built from
/// the same pool while it traded, sent on the state recorded paused, is
/// refused with the program's own error for a paused pool, and every
/// account it names stays as it was, the payer's fee apart.
#[test]
fn a_pool_recorded_paused_is_refused_for_it_and_nothing_moves() {
    let traded = opened(traded_on(&NOW));
    let mut refused = 0;
    for (name, _, fresh, pool) in opened(
        live()
            .into_iter()
            .filter(|(_, case, _)| is_paused(case))
            .collect(),
    ) {
        let pair = pool.pair();
        let (_, _, then, trading) = traded
            .iter()
            .find(|(_, _, _, other)| other.key() == pool.key() && other.pair() == pair)
            .unwrap_or_else(|| panic!("{name}: not recorded while it traded"));
        for input in [pair.quote.mint, pair.base.mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("{name}: {input}, {mode:?}");
                let amount = 1_000_000;
                let answer = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST);
                assert_eq!(
                    answer.unwrap_err(),
                    Refusal::Inactive("the pool is paused"),
                    "{what}"
                );
                let (pays, least) = match mode {
                    Mode::ExactIn => (amount, 1),
                    Mode::ExactOut => (1 << 40, amount),
                };
                let req = request(then, &**trading, &input, pays, least, mode);
                assert!(
                    pool.leg(&req, &fresh.chain(), &fresh.clock()).is_err(),
                    "{what}: a leg of a paused pool"
                );
                let leg = trading.leg(&req, &then.chain(), &then.clock()).unwrap();
                let mut bench = fresh.clone();
                let (trader, payer) = (bench.trader, bench.payer);
                let side = pair.side(&input).unwrap();
                bench
                    .fund(&trader, &input, &side.token_program, req.max_in())
                    .unwrap();
                let keys = names(&leg);
                let before: Vec<_> = keys.iter().map(|key| bench.account(key)).collect();
                let why = bench.run(&leg).unwrap_err();
                assert!(
                    is_the_venues(&why, &program::PROGRAM, PAUSED),
                    "{what}: {why}"
                );
                for (key, had) in keys.iter().zip(before) {
                    let (mut had, mut has) = (had, bench.account(key));
                    if *key == payer {
                        had.as_mut().unwrap().lamports = 0;
                        has.as_mut().unwrap().lamports = 0;
                    }
                    assert_eq!(has, had, "{what}: {key}");
                }
                refused += 1;
            }
        }
    }
    println!("COUNT recorded paused, refused {refused}");
    assert_eq!(refused, LIVE_PAUSED, "swaps of pools recorded paused");
}

/// **What the assembler declares of the bytes a swap loads, on both
/// builds**, to the byte. It counts a program at the larger of the image
/// its module declares and the length it is told the account has
/// (`docs/upgrade.md`): the module's is the longer build's, exact there,
/// and over the shorter one's by the difference of the two and by nothing
/// else. An account a byte longer than the module says is counted whole.
#[test]
fn the_declared_image_counts_both_builds_to_the_byte() {
    assert_eq!(MODULE.info().image, Image::Upgradeable(BEFORE.image));
    let swap_program = recorded(SWAP_CASE).remove(0);
    let mut built = 0;
    for (build, cases, over) in [
        (&BEFORE, recorded(CASES), 0),
        (&NOW, live(), BEFORE.image - NOW.image),
    ] {
        for (name, case, _) in cases {
            let key = pool_of(&case);
            if is_paused(&case) {
                continue;
            }
            assert_eq!(
                case.programs[&program::PROGRAM].image(),
                Image::Upgradeable(build.image),
                "{name}"
            );
            let candidates = held_by(&MODULE, &case, &key);
            let swap_program = (swap_program.0.clone(), swap_program.1.clone());
            let mut market = Market::on(vec![(name.clone(), case), swap_program]);
            let deploy = market.deploy(&[&MODULE]);
            for candidate in candidates {
                let pool = MODULE.open(&candidate, &market.bench.chain()).unwrap();
                for input in [pool.pair().quote.mint, pool.pair().base.mint] {
                    let Some((amount, _)) = priced(&market.bench, &*pool, &input) else {
                        continue;
                    };
                    let what = format!("{name}: {amount} of {input}");
                    let step = [(
                        &*pool,
                        step(&market.bench, &*pool, input, amount, Mode::ExactIn),
                    )];
                    let side = pool.pair().side(&input).unwrap();
                    let trader = market.bench.trader;
                    market
                        .bench
                        .fund(&trader, &input, &side.token_program, amount)
                        .unwrap();
                    let mut declares = |length: Option<u32>| {
                        market.images = length.map(|n| (program::PROGRAM, n)).into_iter().collect();
                        market
                            .build(
                                &deploy,
                                &[(&step, 10_000)],
                                &Ask::EXACT_IN,
                                &market.bench.chain(),
                            )
                            .unwrap_or_else(|why| panic!("{what}: {why:?}"))
                    };
                    let longer = declares(Some(BEFORE.image + 1)).loaded_bytes;
                    let unread = declares(None).loaded_bytes;
                    let read = declares(Some(build.image));
                    assert_eq!(read.loaded_bytes, unread, "{what}");
                    assert_eq!(longer, unread + 1, "{what}");
                    let (_, chain, missing) = counted(&market, &read.instructions).unwrap();
                    assert_eq!(
                        read.loaded_bytes - LOADED_BYTES_HEADROOM,
                        chain
                            + over
                            + missing * (Image::LOADED_ACCOUNT_BASE + UNKNOWN_ACCOUNT_BYTES),
                        "{what}: declared, and what the chain counts"
                    );
                    market
                        .bench
                        .clone()
                        .send(&with_loaded_limit(&read.instructions, read.loaded_bytes))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    built += 1;
                }
            }
        }
    }
    println!("COUNT budgets {built}");
    assert_eq!(built, BUDGETS, "swaps whose bytes were counted");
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

/// **A leg for another wallet pays that wallet**, each way: the program
/// pays into the token account its instruction names, whoever owns it;
/// and what the descriptor says of the venue holds on it.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_all = 0;
    for (name, case, fresh, pool) in pools() {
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
    println!("COUNT legs for another wallet {paid_all}");
    assert_eq!(paid_all, ANOTHER_WALLET, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing: the
/// leg declares no rent, and the trader has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh, pool) in pools() {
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
    assert_eq!(ran_all, ANOTHER_WALLET, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh, pool) in pools() {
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
    takes_to_the_atom(pools(), PINNED, &PINNED_REFUSED_WITH);
}

fn takes_to_the_atom(pools: Vec<Opened>, expected: (usize, usize), errors: &[(u32, usize)]) {
    let (mut ran_all, mut refused) = (0, 0);
    let mut why_not = BTreeMap::new();
    for (name, case, fresh, pool) in pools {
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for out in LADDER.into_iter().chain([2, 3]) {
                let what = format!("{name}: {out} for {input}");
                let mut bench = fresh.clone();
                let mut req = request(&bench, &*pool, &input, 1 << 40, out, Mode::ExactOut);
                match quote(&fresh, &*pool, &input, out, Mode::ExactOut, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert_eq!(quoted.fee_mint, input, "{what}");
                        req.amount_in = quoted.amount - 1;
                        let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                        venue_refuses(&fresh, &*pool, &req, &leg, EXCEEDED_INPUT)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        req.amount_in = quoted.amount;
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
                        *why_not.entry(own_error(&what, &why.unwrap())).or_insert(0) += 1;
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("COUNT pinned: ran {ran_all}, refused {refused}: {why_not:?}");
    assert_eq!(
        (ran_all, refused),
        expected,
        "pinned swaps, refused by both"
    );
    assert_eq!(
        why_not,
        errors.iter().copied().collect(),
        "the program's errors"
    );
}

/// **The most a pool takes is the most the program takes, to the atom**,
/// each way: the largest input the module prices runs, and one atom more
/// is refused by both.
#[test]
fn the_last_atom_of_a_reserve_is_the_programs() {
    for (name, _, fresh, pool) in pools() {
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let priced =
                |amount| quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_ok();
            // The smallest amounts pay nothing: from the first priced up,
            // every amount is, to the last.
            let first = (0..10).map(|n| 1 << n).find(|amount| priced(*amount));
            let Some(mut most) = first else {
                panic!("{name}: {input}: no amount is priced")
            };
            let mut over = 1u64 << 50;
            while over - most > 1 {
                let middle = most + (over - most) / 2;
                if priced(middle) {
                    most = middle;
                } else {
                    over = middle;
                }
            }
            for (amount, runs) in [(most, true), (over, false)] {
                let mut bench = fresh.clone();
                let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                let ran = swap(&mut bench, &*pool, &req).unwrap().ran();
                assert_eq!(
                    ran.is_ok(),
                    runs,
                    "{name}: {amount} of {input}, the most is {most}: {:?}",
                    ran.err()
                );
            }
        }
    }
}

/// **A paused pool trades for neither**: each recorded pool written
/// paused is `inactive` for the module and its legs declined, and the
/// swap built while it traded is refused by the program. A status with
/// its first bit down trades, whatever the others say.
#[test]
fn a_paused_pool_is_refused_by_both() {
    for (name, _, fresh, pool) in pools() {
        let input = pool.pair().base.mint;
        for status in [1u8, 119, 0, 16, 118] {
            let what = format!("{name}: status {status}");
            let paused = status & 1 != 0;
            let mut bench = fresh.clone();
            let mut account = bench.account(&pool.key()).unwrap();
            account.data[PoolState::STATUS_AT] = status;
            assert_eq!(
                MODULE.trading(Role::Pool, &account.data),
                Some(!paused),
                "{what}"
            );
            bench.svm.set_account(pool.key(), account).unwrap();
            let written = pool.reopen(&bench.chain()).unwrap().unwrap();
            let amount = 50;
            let answer = quote(
                &bench,
                &*written,
                &input,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert_eq!(
                matches!(answer, Err(Refusal::Inactive(_))),
                paused,
                "{what}: {answer:?}"
            );
            let req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
            assert_eq!(
                written.leg(&req, &bench.chain(), &bench.clock()).is_err(),
                paused,
                "{what}"
            );
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let side = pool.pair().side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, amount)
                .unwrap();
            assert_eq!(bench.run(&leg).is_err(), paused, "{what}");
        }
    }
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_stableswap::MODULE,
        &dad_venue_stabble_stable::MODULE,
        &dad_venue_saber::MODULE,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("perena-usdc-usdg").remove(0);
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
    let mut images = 0;
    for (name, case, _) in live() {
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
        }
        let ran = &case.programs[&info.program];
        cases_ran.insert((info.program, ran.sha256, ran.deployed_slot));
        assert_eq!(
            (
                ran.loader,
                ran.sha256,
                ran.deployed_slot,
                ran.image,
                ran.len
            ),
            (
                UPGRADEABLE_LOADER,
                unhex(NOW.sha256).unwrap(),
                NOW.deployed_slot,
                NOW.image,
                NOW.len
            ),
            "{name}: the build the chain runs"
        );
        images += 1;
        assert!(info.also_loads.is_empty(), "images to hold here too");
        for (program, image) in dad_tx::budget::IMAGES {
            let Some(recorded) = case.programs.get(&program) else {
                continue;
            };
            assert_eq!(image, recorded.image(), "{name}: the image of {program}");
            images += 1;
        }
    }
    println!("COUNT live images {images}");
    assert_eq!(images, LIVE_IMAGES, "images held to the chain's, live");
    for (build, named) in [&BEFORE, &NOW].into_iter().zip(info.proved) {
        assert_eq!(
            (named.program, named.sha256, named.deployed_slot),
            (
                info.program,
                unhex(build.sha256).unwrap(),
                build.deployed_slot
            )
        );
    }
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
        (2, 2),
        "builds the module names, builds the cases ran"
    );
}
