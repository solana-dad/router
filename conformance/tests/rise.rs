//! **The Rise module against its program.**
//!
//! Every recorded market is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a slippage of zero: a quote one atom
//! above what the program pays fails its comparison. Where the module has
//! no number the program refuses the trade.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, one_atom_short, programs_dir, quote, recorded, request, sealed, swap, swap_alone,
    trades_by_its_bytes, unaccounted, with_input,
};
use dad_conformance::prove::{executable, unhex, upgrade};
use dad_conformance::rpc::UPGRADEABLE_LOADER;
use dad_conformance::{Bench, Case};
use dad_venue::{
    check, Address, Candidate, Decline, Image, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_rise::accounts::MarketState;
use dad_venue_rise::program::PROGRAM;
use dad_venue_rise::MODULE;

const CASES: &str = "rise-";

/// The build the program was upgraded to, as the chain recorded it: every
/// field is held exactly, on every case of `live-cases/`.
const NOW: &str = "8b8cec146f2042979d11e76734f5ac6c038fc8c784f89dde09e3293dc809f72e";
const NOW_DEPLOYED_SLOT: u64 = 487_404_258;
/// The lengths of its program-data account and of its executable.
const NOW_IMAGE: u32 = 1_405_517;
const NOW_LEN: usize = 1_405_472;

/// The length of the program-data account the build before it was in.
const BEFORE_IMAGE: u32 = 1_402_661;

/// The program's own error for a trade paid under its minimum
/// (`SlippageExceeded`).
const UNDER_THE_MINIMUM: u32 = 6_405;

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

/// The cases recorded again on the chain that runs [`NOW`].
fn live() -> Vec<(String, Case, Bench)> {
    sealed("live-cases", include_str!("../live-evidence.txt"), CASES)
}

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
    assert_eq!((read, named), (0, 2_576), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool: the trader receives the quote and gives the
/// amount, and the same swap asked for one atom more is refused by the
/// program for its limit. Where the module has no number, the program
/// refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    pays_to_the_atom(recorded(CASES), (69, 57));
}

/// **The same on the build of slot 487,404,258**: on the states recorded
/// before it, it pays and refuses what the build before it did, and on the
/// states it was recorded running.
#[test]
fn the_new_build_pays_what_the_module_quoted_to_the_atom() {
    let code = executable(&programs_dir(), &unhex(NOW).unwrap()).unwrap();
    assert_eq!(code.len(), NOW_LEN);
    let upgraded = recorded(CASES).into_iter().map(|(name, case, bench)| {
        let bench = upgrade(&bench, &case, &PROGRAM, &code).unwrap();
        (name, case, bench)
    });
    pays_to_the_atom(upgraded.collect(), (69, 57));
    pays_to_the_atom(live(), (69, 57));
}

fn pays_to_the_atom(cases: Vec<(String, Case, Bench)>, expected: (usize, usize)) {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut most_buy, mut most_sale) = (0, 0);
    for (name, case, fresh) in cases {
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
    assert_eq!((ran_all, refused), expected, "swaps run, refused by both");
}

/// The trades the proofs below run on a pool, each way with another amount:
/// a quarter and a third of its coins, and what they fetch.
fn trades(bench: &Bench, pool: &dyn Pool, case: &Case) -> [(bool, u64, u64); 2] {
    let state = MarketState::decode(&case.accounts[&pool_of(case)].data).unwrap();
    let [amount, other] = [state.supply / 4, state.supply / 3];
    let worth = |coins| {
        let coin = pool.pair().base.mint;
        quote(bench, pool, &coin, coins, Mode::ExactIn, Walk::WIDEST)
            .unwrap()
            .amount
    };
    [(true, worth(amount), worth(other)), (false, amount, other)]
}

/// **Another wallet pays**: the fee and the token accounts are the payer's,
/// the amounts the trader's, sent beside the creation of the token accounts
/// and alone. **Another wallet is not paid**: the leg declines it.
#[test]
fn another_wallet_pays_and_none_is_paid() {
    let (mut declined, mut paying) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, amount, _) in trades(&fresh, &*pool, &case) {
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
    assert_eq!((declined, paying), (14, 28));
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
        for (buy, amount, other) in trades(&fresh, &*pool, &case) {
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
    assert_eq!(moved, 14);
}

/// **A trade burns no more than its leg declares, whoever trades**, and
/// what is declared over it is bounded.
#[test]
fn a_trade_burns_what_its_leg_declares_for_every_wallet() {
    let (mut ran_all, mut least, mut most) = (0, u64::MAX, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (buy, amount, _) in trades(&fresh, &*pool, &case) {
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
    assert!(most <= 57_000, "{most} units declared and not burnt");
    assert_eq!(ran_all, 14 * WALLETS);
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// and `dad-tx` declare them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    // The longer of the two builds' accounts: a transaction counts at least it.
    assert_eq!(info.image, Image::Upgradeable(NOW_IMAGE));
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    let before = recorded(CASES).into_iter().map(|case| (case, BEFORE_IMAGE));
    let now = live().into_iter().map(|case| (case, NOW_IMAGE));
    for ((name, case, _), length) in before.chain(now) {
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
        let ran = &case.programs[&PROGRAM];
        if length == NOW_IMAGE {
            assert_eq!(
                (ran.loader, ran.sha256, ran.deployed_slot, ran.len),
                (
                    UPGRADEABLE_LOADER,
                    unhex(NOW).unwrap(),
                    NOW_DEPLOYED_SLOT,
                    NOW_LEN
                ),
                "{name}: the build the chain runs"
            );
        }
        let declared = std::iter::once((PROGRAM, Image::Upgradeable(length)))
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
    assert_eq!(images, 56, "images held to the chain's");
    assert_eq!((info.proved.len(), cases_ran.len()), (2, 2));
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
    assert_eq!(held, 7, "cases held");
}

/// **A coin's market is derived from it**, and the coin of a case opens its
/// market.
#[test]
fn a_coins_market_is_derived_from_the_coin() {
    let mut derived = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let state = MarketState::decode(&case.accounts[&key].data).unwrap();
        let candidates = MODULE.derive(&state.coin);
        assert_eq!(candidates.len(), 1, "{name}");
        assert_eq!(candidates[0].pool, key, "{name}");
        MODULE
            .open(&candidates[0], &fresh.chain())
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        derived += 1;
    }
    assert_eq!(derived, 7);
}

/// The market of a case with `write` done to its account.
fn written(fresh: &Bench, key: Address, write: impl FnOnce(&mut [u8])) -> Bench {
    let mut bench = fresh.clone();
    let mut account = bench.account(&key).unwrap();
    write(&mut account.data);
    bench.svm.set_account(key, account).unwrap();
    bench
}

/// **Quotes and the program agree on every state written over a recorded
/// market**, at amounts drawn around the market's own size: where the module
/// quotes, the program pays the quote and refuses an atom more; where the
/// module has no number, the program refuses the trade.
fn agree(name: &str, case: &Case, bench: &Bench, amounts: &[(bool, u64)]) -> (usize, usize) {
    let pool = open(bench, case);
    let pair = pool.pair();
    let (mut ran_all, mut refused) = (0, 0);
    for &(buy, amount) in amounts {
        let input = if buy { pair.quote.mint } else { pair.base.mint };
        let what = format!("{name}: {amount} of {input}");
        match quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
            Ok(q) => {
                let mut bench = bench.clone();
                let req = request(&bench, &*pool, &input, amount, q.amount, Mode::ExactIn);
                one_atom_short(&bench, &*pool, &req, UNDER_THE_MINIMUM)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", q.amount));
                holds(&bench, case, &*pool, &req, &ran, (amount, q.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                ran_all += 1;
            }
            Err(Refusal::NoDepth) => {
                let mut bench = bench.clone();
                let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                let sent = swap(&mut bench, &*pool, &req).unwrap();
                assert!(sent.outcome.is_err(), "{what}: the program ran it");
                refused += 1;
            }
            Err(refusal) => panic!("{what}: {refusal}"),
        }
    }
    (ran_all, refused)
}

/// Amounts drawn from `seed`: buys up to what raised the market and past
/// it, sales up to its whole supply.
fn drawn(state: &MarketState, seed: u64, count: usize) -> Vec<(bool, u64)> {
    let mut x = seed | 1;
    let mut next = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x
    };
    let held = (state.floor_reserve + state.price_reserve + state.debt).max(state.min_trade);
    (0..count)
        .map(|i| {
            let top = if i % 2 == 0 {
                held.saturating_mul(2)
            } else {
                state.supply.max(2)
            };
            // Every order of magnitude is as likely.
            let bits = 64 - top.leading_zeros();
            (i % 2 == 0, (next() >> (next() % u64::from(bits))) % top + 1)
        })
        .collect()
}

/// **At amounts drawn at random on every market.**
#[test]
fn amounts_drawn_at_random_are_paid_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    for (at, (name, case, fresh)) in recorded(CASES).into_iter().enumerate() {
        let state = MarketState::decode(&case.accounts[&pool_of(&case)].data).unwrap();
        let amounts = drawn(&state, 0x9e37_79b9_7f4a_7c15 ^ at as u64, 120);
        let (ran, no) = agree(&name, &case, &fresh, &amounts);
        (ran_all, refused) = (ran_all + ran, refused + no);
    }
    assert_eq!((ran_all, refused), (704, 136), "swaps run, refused by both");
}

/// What is written over a market's account.
type Write = Box<dyn Fn(&mut [u8])>;

/// Reserves that cannot pay every sale whole.
const HALF: &str = "half its floor";

/// **States mainnet has few or none of**: a line; reserves that cannot pay a
/// sale whole; other fees and shares; a coin that pays its holders. A market
/// whose floor does not follow its trades is not opened.
#[test]
fn written_markets_are_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    for (at, (name, case, fresh)) in recorded(CASES).into_iter().enumerate() {
        let key = pool_of(&case);
        let state = MarketState::decode(&case.accounts[&key].data).unwrap();
        let states: [(&str, Write); 4] = [
            ("a line", Box::new(|d| d[10] = 0)),
            (
                HALF,
                Box::new(move |d| {
                    let half = state.floor_reserve / 2;
                    d[429..437].copy_from_slice(&half.to_le_bytes());
                }),
            ),
            (
                "other fees and shares",
                Box::new(|d| {
                    d[245..249].copy_from_slice(&33_333u32.to_le_bytes());
                    d[249..253].copy_from_slice(&70_001u32.to_le_bytes());
                    d[261..263].copy_from_slice(&1_234u16.to_le_bytes());
                    d[263..265].copy_from_slice(&2_345u16.to_le_bytes());
                    d[265..267].copy_from_slice(&6_421u16.to_le_bytes());
                }),
            ),
            (
                "a holders' tax",
                Box::new(|d| d[637..639].copy_from_slice(&300u16.to_le_bytes())),
            ),
        ];
        let still = written(&fresh, key, |d| d[13] &= !1);
        assert!(matches!(
            MODULE.open(&Candidate::account(key), &still.chain()),
            Err(Refusal::Unsupported(_))
        ));
        for (n, (what, write)) in states.iter().enumerate() {
            let bench = written(&fresh, key, write);
            let mut amounts = drawn(&state, ((at as u64) << 8) + n as u64 + 77, 24);
            if *what == HALF {
                // The program refuses a buy that leaves the floor unbacked,
                // and mainnet holds no such market: its sales alone.
                amounts.retain(|(buy, _)| !buy && state.price_reserve == 0);
            }
            let (ran, no) = agree(&format!("{name}: {what}"), &case, &bench, &amounts);
            println!("{name}: {what}: {ran} ran, {no} refused");
            (ran_all, refused) = (ran_all + ran, refused + no);
        }
    }
    assert_eq!((ran_all, refused), (448, 116), "swaps run, refused by both");
}

/// **A market closed one way is refused that way by both**, and trades the
/// other.
#[test]
fn a_market_closed_one_way_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (bit, input) in [
            (MarketState::CAN_BUY, pair.quote.mint),
            (MarketState::CAN_SELL, pair.base.mint),
        ] {
            let mut closed = written(&fresh, key, |d| d[MarketState::FLAGS_AT] &= !(bit as u8));
            let after = open(&closed, &case);
            assert!(
                matches!(
                    quote(
                        &closed,
                        &*after,
                        &input,
                        1_000_000_000,
                        Mode::ExactIn,
                        Walk::WIDEST
                    ),
                    Err(Refusal::Inactive(_))
                ),
                "{name}: {input}"
            );
            let req = request(&fresh, &*pool, &input, 1_000_000_000, 0, Mode::ExactIn);
            let sent = swap(&mut closed, &*pool, &req).unwrap();
            assert!(sent.outcome.is_err(), "{name}: {input}: the program ran it");
            refused += 1;
        }
    }
    assert_eq!(refused, 14);
}
