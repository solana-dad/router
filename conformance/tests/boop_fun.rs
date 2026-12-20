//! **The Boop.fun module against the launch-curve program.**
//!
//! Every recorded curve (a deep one of each formula, one that charges 200
//! basis points, one with nothing sold, and one graduated) is opened by the
//! module from the bench's accounts. The module quotes, builds, and the
//! program runs what it built with a slippage of zero: a quote one atom
//! above what the program pays reverts, one atom below fails the
//! comparison. SOL is lamports either way, and what moves of them is held to
//! the lamport by `proof::holds`: no lamport leaves the payer beyond the fee,
//! the token accounts it creates and the trade's own amounts.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_the_venues, names, one_atom_short, quote, recorded, request, swap, swap_alone,
    trades_by_its_bytes, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{check, Address, Candidate, LegReq, Mode, Pool, Query, Refusal, Role, Venue, Walk};
use dad_venue_boop_fun::accounts::{Config, CurveState};
use dad_venue_boop_fun::program::{self, CONFIG, PROGRAM};
use dad_venue_boop_fun::{BoopPool, MODULE};

const CASES: &str = "boop-fun-";

/// The program's own errors, by their numbers and the names its IDL gives
/// them: a trade paid under its minimum (`AmountOutTooLow`), a trade of a
/// curve that graduated (`InvalidBondingCurveStatus`), and every trade
/// while the config is paused (`Paused`).
const AMOUNT_OUT_TOO_LOW: u32 = 6_001;
const INVALID_STATUS: u32 = 6_009;
const PAUSED: u32 = 6_025;
/// The framework's error for an account the program expects and finds
/// empty (`AccountNotInitialized`): a graduated curve's closed vault.
const ACCOUNT_NOT_INITIALIZED: u32 = 3_012;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a curve is asked for, each way: from an atom to more than
/// any curve takes.
const LADDER: [u64; 9] = [
    1,
    1_000,
    1_000_003,
    100_000_000,
    10_000_000_000,
    123_456_789_012,
    10_000_000_000_000,
    1_000_000_000_000_000,
    100_000_000_000_000_000,
];

/// The curve of a case: the one account of it that is a curve.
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

fn typed(bench: &Bench, case: &Case) -> BoopPool {
    BoopPool::at(pool_of(case), &bench.chain()).unwrap()
}

fn trades(bench: &Bench, case: &Case) -> bool {
    typed(bench, case).state().status == 0
}

fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(_, case, bench)| trades(bench, case))
        .collect()
}

/// What the program takes for `amount` of `input`, as the module prices
/// it: the amount, or less where a buy fills the curve.
fn takes(bench: &Bench, case: &Case, input: &Address, amount: u64) -> u64 {
    let clock = bench.clock();
    typed(bench, case)
        .traded(&Query {
            accounts: &bench.chain(),
            clock: &clock,
            input: *input,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .unwrap()
        .takes
}

/// **What a swap of `amount` pays**: the module's quote, or, for a buy
/// past what fills the curve, which the quote refuses (`no_depth`), what
/// [`BoopPool::traded`] prices of it; and whether it was the latter.
fn priced(
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
) -> (Result<dad_venue::Quoted, Refusal>, bool) {
    let quoted = quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST);
    if quoted != Err(Refusal::NoDepth) || *input != WRAPPED_SOL_MINT {
        return (quoted, false);
    }
    let clock = bench.clock();
    let traded = typed(bench, case).traded(&Query {
        accounts: &bench.chain(),
        clock: &clock,
        input: *input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    });
    match traded {
        Ok(trade) => {
            assert!(trade.takes < amount, "a whole buy the quote refused");
            let quoted = dad_venue::Quoted {
                amount: trade.amount,
                fee_amount: trade.fee,
                fee_mint: WRAPPED_SOL_MINT,
                walk_steps: None,
            };
            (Ok(quoted), true)
        }
        Err(refusal) => (Err(refusal), false),
    }
}

/// The lamports of the curve's fee vault, as the bench holds it.
fn fees_vault(bench: &Bench, case: &Case) -> (Address, i128) {
    let mint = typed(bench, case).state().mint;
    let [_, _, fees] = program::vaults(&mint).unwrap();
    (fees, 0)
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named, mut graduated) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{name}: read");
            if !trades(&fresh, &case) {
                graduated += 1;
                continue;
            }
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
    assert_eq!(
        (read, named, graduated),
        (10, 1_056, 2),
        "accounts read, accounts named, ways of a curve that does not trade"
    );
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every curve that trades: the recipient receives the
/// quote, the trader gives what the module says the program takes, the fee
/// vault receives the fee the quote states, and the same swap asked for one
/// atom more is refused by the program for its limit. Where the module has
/// no number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut kept_back, mut too_much) = (0, 0, 0, 0);
    let mut budgeted = 0;
    let (mut most_buy, mut most_sale) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let (fees, _) = fees_vault(&fresh, &case);
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == WRAPPED_SOL_MINT;
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                let (quoted, budget) = priced(&fresh, &case, &*pool, &input, amount);
                budgeted += u32::from(budget);
                match quoted {
                    Ok(quoted) => {
                        assert_eq!(quoted.fee_mint, WRAPPED_SOL_MINT, "{what}");
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        // A buy of many times what fills its curve: its
                        // minimum, scaled up, is past what the instruction
                        // carries, and the leg is declined.
                        if let Err(dad_venue::Decline::Layout(why)) =
                            pool.leg(&req, &bench.chain(), &bench.clock())
                        {
                            assert!(why.contains("past a u64"), "{what}: {why}");
                            assert!(takes(&fresh, &case, &input, amount) < amount / 100);
                            too_much += 1;
                            continue;
                        }
                        one_atom_short(&bench, &*pool, &req, AMOUNT_OUT_TOO_LOW)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let taken = takes(&fresh, &case, &input, amount);
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &case, &*pool, &req, &ran, (taken, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let coin = if buy {
                            ran.outcome.token_delta(&ran.leg.destination)
                        } else {
                            -ran.outcome.token_delta(&ran.leg.source)
                        };
                        assert_eq!(
                            coin,
                            i128::from(if buy { quoted.amount } else { taken }),
                            "{what}: the coin"
                        );
                        assert_eq!(
                            ran.outcome.lamport_delta(&fees),
                            i128::from(quoted.fee_amount),
                            "{what}: the fee"
                        );
                        kept_back += u32::from(taken < amount);
                        assert_eq!(budget, taken < amount, "{what}: refused by the quote");
                        let units = ran.leg_units();
                        if buy {
                            most_buy = most_buy.max(units);
                        } else {
                            most_sale = most_sale.max(units);
                        }
                        println!("{what}: {} out, burnt {units}", quoted.amount);
                        // The row `venues/boop-fun/tests/data/swaps.in` keeps.
                        println!(
                            "ROW {name} {} {amount} {} {} {taken}",
                            if buy { "buy" } else { "sell" },
                            quoted.amount,
                            quoted.fee_amount
                        );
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
    assert_eq!(
        (ran_all, refused, kept_back, too_much),
        (46, 14, 4, 12),
        "swaps run, refused by both, buys that filled their curve, legs declined"
    );
    assert_eq!(
        budgeted,
        4 + 12,
        "buys past their curve, which the quote refuses"
    );
}

/// **Another wallet is paid a buy's coins**, into its token account, the
/// trader giving the lamports; a sale's leg for another wallet is declined,
/// its lamports being the signer's own.
#[test]
fn a_buy_pays_another_wallet_and_a_sale_only_the_signer() {
    let (mut ran_all, mut declined) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let req = LegReq {
            recipient: ANOTHER,
            ..request(&fresh, &*pool, &pair.base.mint, 1_000_000, 1, Mode::ExactIn)
        };
        assert!(
            matches!(
                pool.leg(&req, &fresh.chain(), &fresh.clock()),
                Err(dad_venue::Decline::Recipient(_))
            ),
            "{name}"
        );
        declined += 1;
        {
            let (input, amount) = (pair.quote.mint, 100_000_000u64);
            let what = format!("{name}: {amount} of {input}");
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let mut bench = fresh.clone();
            let req = LegReq {
                recipient: ANOTHER,
                ..request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn)
            };
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted.amount),
                "{what}: the other wallet's coins"
            );
            ran_all += 1;
        }
    }
    assert_eq!(
        (ran_all, declined),
        (4, 4),
        "buys that paid another wallet, sales declined"
    );
}

/// **Another wallet pays**: the fee and the token account are the payer's,
/// the amounts the trader's, each way, sent beside the creation of the
/// token account and alone.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in trading() {
        let mut base = fresh.clone();
        base.payer = ANOTHER;
        let pool = open(&base, &case);
        let pair = pool.pair();
        for (input, amount) in [
            (pair.quote.mint, 1_000_000_000u64),
            (pair.base.mint, 10_000_000_000_000),
        ] {
            // A curve with nothing sold pays no sale.
            let Ok(quoted) = quote(&base, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            for alone in [false, true] {
                let mut bench = base.clone();
                let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                let sent = if alone {
                    swap_alone(&mut bench, &*pool, &req)
                } else {
                    swap(&mut bench, &*pool, &req)
                };
                let ran = sent
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 14);
}

/// **The leg's input is where it says**: another amount written at
/// `amount_in_at` is the amount traded, and the quote of that amount is
/// what the program pays; a minimum of zero is the request's, which the
/// program takes. A buy that fills its curve names no place.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut moved, mut no_place) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, amount, other) in [
            (pair.quote.mint, 1_000_000_000u64, 2_345_678_901u64),
            (pair.base.mint, 10_000_000_000_000, 12_345_678_901_234),
        ] {
            // A curve with nothing sold pays no sale.
            let Ok(then) = quote(&fresh, &*pool, &input, other, Mode::ExactIn, Walk::WIDEST) else {
                continue;
            };
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, 0, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, other)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            holds(
                &bench,
                &case,
                &*pool,
                &LegReq {
                    amount_in: other,
                    ..req
                },
                &ran,
                (other, then.amount),
            )
            .unwrap_or_else(|why| panic!("{name}: {why}"));
            moved += 1;
        }
        // Past the target the leg names no place for its input.
        let req = request(
            &fresh,
            &*pool,
            &pair.quote.mint,
            500_000_000_000,
            1,
            Mode::ExactIn,
        );
        let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
        assert_eq!(leg.amount_in_at, None, "{name}");
        no_place += 1;
    }
    assert_eq!((moved, no_place), (7, 4));
}

/// **A coin's first buy pays for the curve's fee vault**: with no vault at
/// its address, the program makes it in the buy, and the buyer is charged
/// the rent the leg states and nothing else; where another wallet pays, it
/// sends the rent ahead, and the trader gives its amount alone. The quote is
/// the same, and so is a sale's leg.
#[test]
fn a_first_buy_pays_the_rent_of_the_fee_vault_the_leg_states() {
    let (mut ran_all, mut most, mut most_ahead) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let (fees, _) = fees_vault(&fresh, &case);
        let mut without = fresh.clone();
        let rent = without.account(&fees).unwrap().lamports;
        let mut gone = without.account(&fees).unwrap();
        (gone.lamports, gone.data) = (0, Vec::new());
        without.svm.set_account(fees, gone).unwrap();
        for payer in [without.payer, ANOTHER] {
            let mut bench = without.clone();
            bench.payer = payer;
            let ahead = payer != bench.trader;
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let (input, amount) = (pair.quote.mint, 1_000_000_000u64);
            let quoted = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            println!("{name}: rent {}, held {rent}", leg.payer_rent);
            assert_eq!(leg.rent_ahead, if ahead { leg.payer_rent } else { 0 });
            assert_eq!(leg.before.len(), usize::from(ahead), "{name}");
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            assert_eq!(
                ran.outcome.lamport_delta(&fees),
                i128::from(quoted.fee_amount) + i128::from(leg.payer_rent),
                "{name}: the vault"
            );
            let units = ran.leg_units();
            println!(
                "{name}: ahead {ahead}: burnt {units} of {}",
                leg.compute_units
            );
            if ahead {
                most_ahead = most_ahead.max(units);
            } else {
                most = most.max(units);
            }
            ran_all += 1;
        }
        // A sale's leg asks nothing for the vault.
        let pool = open(&without, &case);
        let req = request(
            &without,
            &*pool,
            &pool.pair().base.mint,
            1_000_000,
            0,
            Mode::ExactIn,
        );
        let leg = pool.leg(&req, &without.chain(), &without.clock()).unwrap();
        assert_eq!(leg.payer_rent, 0, "{name}");
    }
    println!("the most a first buy burnt {most}, paid ahead {most_ahead}");
    assert_eq!(ran_all, 8);
}

/// **A trade burns no more than its leg declares, whoever trades**: the
/// program derives the coin's addresses and, in a sale, the seller's token
/// account, each from bump 255 down, so the units move with the coin and
/// the wallet. The leg counts them: what is left over is the same few hundred
/// units to 2,500 for every wallet of the bench.
#[test]
fn a_trade_burns_what_its_leg_declares_for_every_wallet() {
    let (mut ran_all, mut least, mut most) = (0, u64::MAX, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for who in 0..WALLETS {
                let mut bench = fresh.as_wallet(who);
                let amount = 10_000_000_000;
                // A curve with nothing sold pays no sale.
                let Ok(q) = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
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
    assert!(most <= 2_500, "{most} units declared and not burnt");
    assert_eq!(ran_all, 56);
}

/// **A graduated curve is refused by both**: no quote either way, and the
/// trade built for it is refused by the program for the curve's status.
#[test]
fn a_graduated_curve_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        if trades(&fresh, &case) {
            continue;
        }
        let pool = open(&fresh, &case);
        trades_by_its_bytes(&MODULE, &fresh, &*pool, false, &name).unwrap();
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(matches!(
                quote(
                    &fresh,
                    &*pool,
                    &input,
                    1_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::Inactive(_))
            ));
            assert!(pool
                .leg(
                    &request(&fresh, &*pool, &input, 1_000_000, 0, Mode::ExactIn),
                    &fresh.chain(),
                    &fresh.clock()
                )
                .is_err());
        }
        // The same curve written as trading, then its status put back:
        // the leg built while it traded is refused by the program.
        let key = pool.key();
        let mut writable = fresh.clone();
        let mut account = writable.account(&key).unwrap();
        let status = account.data[CurveState::STATUS_AT];
        account.data[CurveState::STATUS_AT] = 0;
        writable.svm.set_account(key, account.clone()).unwrap();
        let trading_pool = open(&writable, &case);
        let req = request(
            &writable,
            &*trading_pool,
            &pair.quote.mint,
            1_000_000,
            0,
            Mode::ExactIn,
        );
        let leg = trading_pool
            .leg(&req, &writable.chain(), &writable.clock())
            .unwrap();
        writable.create_token_accounts(&leg).unwrap();
        account.data[CurveState::STATUS_AT] = status;
        writable.svm.set_account(key, account).unwrap();
        let why = writable.run(&leg).unwrap_err();
        // Its token vault was closed at its migration: the program refuses
        // the account before it reads the status.
        assert!(
            is_the_venues(&why, &PROGRAM, INVALID_STATUS)
                || is_the_venues(&why, &PROGRAM, ACCOUNT_NOT_INITIALIZED),
            "{name}: {why}"
        );
        refused += 1;
    }
    assert_eq!(refused, 1);
}

/// **A paused config stops every curve, for the module and the program**:
/// the config written paused, no quote either way, and the trade built
/// before is refused by the program.
#[test]
fn a_paused_config_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let mut paused = fresh.clone();
        let mut config = paused.account(&CONFIG).unwrap();
        config.data[Config::PAUSED_AT] = 1;
        paused.svm.set_account(CONFIG, config).unwrap();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            assert!(
                matches!(
                    quote(
                        &paused,
                        &*pool,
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
            if input != WRAPPED_SOL_MINT {
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &TOKEN_PROGRAM, 1_000_000)
                    .unwrap();
            }
            let why = bench.run(&leg).unwrap_err();
            assert!(is_the_venues(&why, &PROGRAM, PAUSED), "{what}: {why}");
            refused += 1;
        }
    }
    assert_eq!(refused, 8);
}

/// **A coin's curve is derived from the coin**, and the coin of a case
/// opens its curve.
#[test]
fn a_coins_curve_is_derived_from_the_coin() {
    let mut derived = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let mint = typed(&fresh, &case).state().mint;
        let candidates = MODULE.derive(&mint);
        assert_eq!(candidates.len(), 1, "{name}");
        assert_eq!(candidates[0].pool, key, "{name}");
        assert!(
            MODULE.open(&candidates[0], &fresh.chain()).is_ok(),
            "{name}"
        );
        // Another coin's candidate does not open this curve.
        let other = Candidate::of_mint(key, WRAPPED_SOL_MINT);
        assert!(MODULE.open(&other, &fresh.chain()).is_err(), "{name}");
        derived += 1;
    }
    assert_eq!(derived, 5);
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
        let ran = case
            .programs
            .get(&info.program)
            .unwrap_or_else(|| panic!("{name}: the venue's program is not in the case"));
        cases_ran.insert((info.program, ran.sha256, ran.deployed_slot));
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
    assert_eq!(images, 20, "images held to the chain's");
    for build in info.proved {
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
    assert_eq!((info.proved.len(), cases_ran.len()), (1, 1));
}

/// **What each recorded curve says before it is opened** holds against the
/// curve opened from it, and what it works out against its quotes, on every
/// case.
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

/// **The module registers beside the others**, and a curve's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_moonit::MODULE,
        &dad_venue_pumpfun::MODULE,
        &dad_venue_raydium_launchlab::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("boop-fun-deep").remove(0);
    let key = pool_of(&case);
    let account = &case.accounts[&key];
    let roles: Vec<(Address, Role)> = registry
        .roles(&account.owner, &account.data)
        .map(|(venue, role)| (venue.info().program, role))
        .collect();
    assert_eq!(roles, [(program::PROGRAM, Role::Pool)]);
}
