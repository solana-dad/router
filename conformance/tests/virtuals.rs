//! **The Virtuals module against its program.**
//!
//! Every recorded curve (the deepest, one whose vaults the program searches
//! longest for, a thin one, one that never launched and one that moved to
//! its pool) is opened by the module from the bench's accounts. The module
//! quotes, builds, and the program runs what it built with a slippage of
//! zero: a buy by what it receives and by what it may spend, a sale by what
//! it gives. A limit one atom tighter than what the program moves reverts.
//! A buy of an amount to spend also runs in every place of a route through
//! the deployed `swap` program.

use std::sync::Arc;

use dad_assembler::{Built, Declined, Form};
use dad_conformance::bench::WALLETS;
use dad_conformance::proof::{
    holds, names, one_atom_short, quote, recorded, request, swap, swap_alone, trades_by_its_bytes,
    unaccounted, with_input,
};
use dad_conformance::route::{chain, land, step, Ask, Market};
use dad_conformance::{Bench, Case};
use dad_search::route::Step;
use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda::ata;
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Query, Refusal, Role, Venue, Walk,
};
use dad_venue_virtuals::accounts::CurveState;
use dad_venue_virtuals::program::{PROGRAM, VIRTUAL_MINT};
use dad_venue_virtuals::{VirtualsPool, MODULE};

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

/// The VIRTUAL a buy is given to spend, an amount no cost and its fee add up
/// to (100 past a multiple of 101) among them.
const BUDGETS: [u64; 10] = [
    1,
    22,
    100,
    10_000,
    1_000_099,
    1_000_000_007,
    77_777_777_777,
    1_000_000_000_000,
    30_000_000_000_000,
    u64::MAX / 4,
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

/// **An amount to spend buys what the module quoted, to the atom, and
/// spends what it says**, at every size on every curve: the amount, or an
/// atom of VIRTUAL less, which stays with the trader; more on a curve all
/// but emptied, by less than one more atom of the coin costs. That atom more
/// is refused by the program at that amount.
#[test]
fn an_amount_to_spend_buys_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut left) = (0, [0; 3]);
    for (name, case, fresh) in trading() {
        let pool = VirtualsPool::at(pool_of(&case), &fresh.chain()).unwrap();
        for budget in BUDGETS {
            let what = format!("{name}: {budget} to spend");
            let q = Query {
                accounts: &fresh.chain(),
                clock: &fresh.clock(),
                input: VIRTUAL_MINT,
                amount: budget,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            };
            let (coins, trade) = pool
                .traded(&q)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            assert_eq!(pool.quote(&q).unwrap().amount, coins, "{what}");
            let req = request(&fresh, &pool, &VIRTUAL_MINT, budget, coins, Mode::ExactIn);
            one_atom_short(&fresh, &pool, &req, PAST_THE_LIMIT)
                .unwrap_or_else(|why| panic!("{what}: an atom more: {why}"));
            let mut bench = fresh.clone();
            let ran = swap(&mut bench, &pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: quoted {coins}: {why}"));
            holds(&bench, &case, &pool, &req, &ran, (trade.amount, coins))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                (
                    ran.outcome.token_delta(&ran.leg.source),
                    ran.outcome.token_delta(&ran.leg.destination),
                ),
                (-i128::from(trade.amount), i128::from(coins)),
                "{what}"
            );
            // Two atoms or more only where the curve is all but emptied, and
            // an atom of its coin costs more than one.
            let over = budget - trade.amount;
            let next = pool
                .traded(&Query {
                    amount: coins + 1,
                    mode: Mode::ExactOut,
                    ..q
                })
                .map_or(u64::MAX, |(_, next)| next.amount);
            assert!(next > budget, "{what}");
            assert!(over < 2 || next - trade.amount > 1, "{what}: {over} left");
            left[usize::try_from(over.min(2)).unwrap()] += 1;
            ran_all += 1;
        }
    }
    assert_eq!((ran_all, left), (30, [24, 3, 3]), "buys run, atoms left");
}

/// The venue and the pools beside it in a route: USDC to VIRTUAL, and the
/// coin to SOL, on two recorded CPMM pools whose other side is written over
/// ([`paired`]).
struct Scene {
    market: Market,
    curve: Arc<dyn Pool>,
    into: Arc<dyn Pool>,
    out: Arc<dyn Pool>,
}

const USDC: Address = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
const USD1: Address = Address::from_str_const("USD1ttGY1N17NEEHLmELoaybftRBUSErhqYiQzvEmuB");
const CPMM: &dyn Venue = &dad_venue_raydium_cpmm::MODULE;

impl Scene {
    fn of(curve: &str) -> Scene {
        let cases = [curve, "raydium-cpmm-sol-usdc", "raydium-cpmm-trade-5000"];
        let mut market = Market::of(&cases);
        let curve = market.pool(&MODULE);
        let coin = curve.pair().base.mint;
        paired(
            &mut market,
            USDC,
            WRAPPED_SOL_MINT,
            VIRTUAL_MINT,
            50_000_000_000_000,
        );
        paired(&mut market, USD1, USD1, coin, 100_000_000_000_000);
        let trading = |mint| {
            let mut pools = market.pools(CPMM).into_iter();
            pools
                .find(|pool| pool.pair().side(&mint).is_some())
                .unwrap()
        };
        let (into, out) = (trading(VIRTUAL_MINT), trading(coin));
        Scene {
            market,
            curve,
            into,
            out,
        }
    }

    /// The route of `amount` through `pools`, as it is built now.
    fn built(
        &self,
        deploy: &dad_assembler::Deploy,
        pools: &[&dyn Pool],
        amount: u64,
        slippage_bps: u32,
    ) -> (Vec<Step>, Result<Built, Declined>) {
        let input = if pools[0].key() == self.into.key() {
            USDC
        } else {
            VIRTUAL_MINT
        };
        let steps = chain(&self.market.bench, pools, input, amount);
        let route: Vec<_> = pools.iter().copied().zip(steps.iter().copied()).collect();
        let ask = Ask {
            slippage_bps,
            ..Ask::EXACT_IN
        };
        let accounts = self.market.bench.chain();
        let built = self
            .market
            .build(deploy, &[(&route, 10_000)], &ask, &accounts);
        (steps, built)
    }

    fn fund(&mut self, mint: &Address, amount: u64) {
        let trader = self.market.bench.trader;
        self.market
            .bench
            .fund(&trader, mint, &TOKEN_PROGRAM, amount)
            .unwrap();
    }

    fn own(&self, mint: &Address) -> Address {
        ata(&self.market.bench.trader, &TOKEN_PROGRAM, mint).unwrap()
    }

    /// The coins `given` VIRTUAL are quoted at, and what they cost.
    fn bought(&self, given: u64) -> (u64, u64) {
        let bench = &self.market.bench;
        let curve = VirtualsPool::at(self.curve.key(), &bench.chain()).unwrap();
        let (coins, trade) = curve
            .traded(&Query {
                accounts: &bench.chain(),
                clock: &bench.clock(),
                input: VIRTUAL_MINT,
                amount: given,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .unwrap();
        (coins, trade.amount)
    }
}

/// **A recorded CPMM pool of `known`, its side of `from` made one of `to`**:
/// the mint its account names, and a vault that holds `amount` of it.
/// Everything the program checks a pool by stays as it was.
fn paired(market: &mut Market, known: Address, from: Address, to: Address, amount: u64) {
    let mut pools = market.pools(CPMM).into_iter();
    let key = pools
        .find(|pool| pool.pair().side(&known).is_some())
        .expect("a pool of the mint")
        .key();
    let bench = &mut market.bench;
    let mut pool = bench.account(&key).unwrap();
    let side = [168, 200]
        .into_iter()
        .position(|at| pool.data[at..at + 32] == from.to_bytes())
        .expect("a side of the pool");
    pool.data[168 + 32 * side..][..32].copy_from_slice(&to.to_bytes());
    let vault = Address::try_from(&pool.data[72 + 32 * side..][..32]).unwrap();
    bench.svm.set_account(key, pool).unwrap();
    let mut held = bench.account(&vault).unwrap();
    held.data[..32].copy_from_slice(&to.to_bytes());
    held.data[64..72].copy_from_slice(&amount.to_le_bytes());
    // Not wrapped SOL any more.
    held.data[109..121].fill(0);
    bench.svm.set_account(vault, held).unwrap();
}

/// **An amount to spend buys the quote in every place of a route**, through
/// the deployed `swap` program and on the curve's own: alone, with a row for
/// the venue and without one; first, its coins sold for SOL after it; last,
/// for what USDC was swapped into; and in the middle. The trader receives
/// the quote of the last step to the atom, the curve is paid what the module
/// says, and what is left of the VIRTUAL stays in the trader's account,
/// which the route leaves open.
#[test]
fn an_amount_to_spend_buys_its_quote_in_every_place_of_a_route() {
    let mut left_all = std::collections::BTreeSet::new();
    let mut landed_all = 0;
    for (name, _, _) in trading() {
        for (place, amounts) in [
            ("direct", [1_000_000_033, 100, 77_777_777_777]),
            ("alone", [1_000_000_033, 100, 77_777_777_777]),
            ("first", [1_000_000_033, 5_000_100, 77_777_777_777]),
            ("last", [1_000_000, 3_333_333, 40_000_007]),
            ("middle", [1_000_000, 3_333_333, 40_000_007]),
        ] {
            for amount in amounts {
                let what = format!("{name}: {place}, {amount}");
                let mut scene = Scene::of(&name);
                let deploy = match place {
                    "direct" => scene.market.deploy(&[]),
                    _ => scene.market.deploy(&[&MODULE, CPMM]),
                };
                let (into, curve, out) =
                    (scene.into.clone(), scene.curve.clone(), scene.out.clone());
                let pools: &[&dyn Pool] = match place {
                    "first" => &[&*curve, &*out],
                    "last" => &[&*into, &*curve],
                    "middle" => &[&*into, &*curve, &*out],
                    _ => &[&*curve],
                };
                let after_another = matches!(place, "last" | "middle");
                let input = if after_another { USDC } else { VIRTUAL_MINT };
                scene.fund(&input, amount);
                let (steps, built) = scene.built(&deploy, pools, amount, 0);
                let built = built.unwrap_or_else(|why| panic!("{what}: {why:?}"));
                let form = match place {
                    "direct" => Form::Direct,
                    _ => Form::Route,
                };
                assert_eq!(built.form, form, "{what}");
                let landed = land(&scene.market, &built, &built.instructions)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));

                let given = steps[usize::from(after_another)].amount_in;
                let (coins, spent) = scene.bought(given);
                assert_eq!(steps[usize::from(after_another)].amount_out, coins);
                let left = given - spent;
                left_all.insert(left);
                let rent = landed.outcome.lamport_delta(&scene.own(&VIRTUAL_MINT));
                let moved = |mint: &Address| landed.outcome.token_delta(&scene.own(mint));
                let coin = curve.pair().base.mint;
                if after_another {
                    assert_eq!(moved(&USDC), -i128::from(amount), "{what}");
                    assert_eq!(moved(&VIRTUAL_MINT), i128::from(left), "{what}");
                    // The account the route made is there after it.
                    assert!(rent > 0, "{what}");
                } else {
                    assert_eq!(moved(&VIRTUAL_MINT), -i128::from(spent), "{what}");
                }
                let paid = i128::from(steps.last().unwrap().amount_out);
                if matches!(place, "first" | "middle") {
                    assert_eq!(moved(&coin), 0, "{what}");
                    let trader = scene.market.bench.trader;
                    let gained = landed.outcome.lamport_delta(&trader) + rent;
                    assert_eq!(gained + i128::from(landed.outcome.fee), paid, "{what}");
                } else {
                    assert_eq!(moved(&coin), paid, "{what}");
                }
                landed_all += 1;
            }
        }
    }
    assert_eq!(landed_all, 45);
    assert_eq!(left_all.into_iter().collect::<Vec<_>>(), [0, 1]);
}

/// **A sale on one curve pays for a buy on another**, both as recorded:
/// what the buy receives is its quote to the atom.
#[test]
fn a_sale_on_one_curve_pays_for_a_buy_on_another() {
    for (sold, bought) in [
        ("virtuals-deep", "virtuals-searched"),
        ("virtuals-searched", "virtuals-deep"),
    ] {
        let mut market = Market::of(&[sold, bought]);
        let deploy = market.deploy(&[&MODULE]);
        let of = |name: &str| {
            let case = Case::load(&dad_conformance::proof::cases_dir().join(name)).unwrap();
            let key = pool_of(&case);
            let mut pools = market.pools(&MODULE).into_iter();
            pools.find(|pool| pool.key() == key).unwrap()
        };
        let (first, second) = (of(sold), of(bought));
        let (from, to) = (first.pair().base.mint, second.pair().base.mint);
        let amount = 1_234_567_890_123;
        let trader = market.bench.trader;
        market
            .bench
            .fund(&trader, &from, &TOKEN_PROGRAM, amount)
            .unwrap();
        let steps = chain(&market.bench, &[&*first, &*second], from, amount);
        let route = [(&*first, steps[0]), (&*second, steps[1])];
        let accounts = market.bench.chain();
        let built = market
            .build(&deploy, &[(&route, 10_000)], &Ask::EXACT_IN, &accounts)
            .unwrap();
        assert_eq!(built.form, Form::Route);
        let landed = land(&market, &built, &built.instructions).unwrap();
        let moved = |mint: &Address| {
            landed
                .outcome
                .token_delta(&ata(&trader, &TOKEN_PROGRAM, mint).unwrap())
        };
        assert_eq!(moved(&from), -i128::from(amount));
        assert_eq!(moved(&to), i128::from(steps[1].amount_out));
        assert!((0..=1).contains(&moved(&VIRTUAL_MINT)));
    }
}

/// **What a buy receives is fixed when it is built**: fed less than its
/// coins cost, or landed on a curve that sold first, the program refuses it
/// and the transaction with it, whatever slippage the request accepts; fed
/// more, it buys the same coins and the rest stays with the trader.
#[test]
fn a_buy_receives_its_quote_or_nothing() {
    let refused = format!("Custom({PAST_THE_LIMIT})");
    let amount = 3_333_333;
    // The VIRTUAL the first pool holds when the route lands, against what
    // it held when it was built.
    for (held, lands) in [
        (50_000_000_000_000, true),
        (50_200_000_000_000, true),
        (49_800_000_000_000, false),
    ] {
        let mut scene = Scene::of("virtuals-deep");
        let deploy = scene.market.deploy(&[&MODULE, CPMM]);
        let (into, curve) = (scene.into.clone(), scene.curve.clone());
        scene.fund(&USDC, amount);
        let (steps, built) = scene.built(&deploy, &[&*into, &*curve], amount, 100);
        let built = built.unwrap();
        paired(&mut scene.market, USDC, VIRTUAL_MINT, VIRTUAL_MINT, held);
        let landed = land(&scene.market, &built, &built.instructions);
        if !lands {
            let why = landed
                .err()
                .unwrap_or_else(|| panic!("fed less than the coins cost"));
            assert!(why.contains(&refused), "{why}");
            continue;
        }
        let landed = landed.unwrap();
        let given = chain(&scene.market.bench, &[&*into], USDC, amount)[0].amount_out;
        let (_, spent) = scene.bought(steps[1].amount_in);
        let moved = |mint: &Address| landed.outcome.token_delta(&scene.own(mint));
        let coin = curve.pair().base.mint;
        assert_eq!(moved(&coin), i128::from(steps[1].amount_out));
        assert_eq!(moved(&VIRTUAL_MINT), i128::from(given - spent));
        assert_eq!(held > 50_000_000_000_000, given - spent > 1);
    }
    // Another buy lands first.
    for rows in [&[][..], &[&MODULE as &dyn Venue][..]] {
        let mut scene = Scene::of("virtuals-deep");
        let deploy = scene.market.deploy(rows);
        let curve = scene.curve.clone();
        let budget = 1_000_000_000;
        scene.fund(&VIRTUAL_MINT, budget);
        let (_, built) = scene.built(&deploy, &[&*curve], budget, 1_000);
        let built = built.unwrap();
        let (coins, _) = scene.bought(budget);
        let bench = &mut scene.market.bench;
        let first = request(bench, &*curve, &VIRTUAL_MINT, budget, coins, Mode::ExactIn);
        swap(bench, &*curve, &first).unwrap().ran().unwrap();
        scene.fund(&VIRTUAL_MINT, budget);
        let landed = land(&scene.market, &built, &built.instructions);
        let why = landed
            .err()
            .unwrap_or_else(|| panic!("the coins cost more"));
        assert!(why.contains(&refused), "{why}");
    }
}

/// **An exact output of coins, two steps before it**: the first step is
/// asked for what the coins cost, and the trader receives them to the atom.
#[test]
fn an_exact_output_of_coins_after_another_step_is_received() {
    let mut scene = Scene::of("virtuals-deep");
    let deploy = scene.market.deploy(&[&MODULE, CPMM]);
    let (into, curve) = (scene.into.clone(), scene.curve.clone());
    let bench = &scene.market.bench;
    let coins = 7_000_000_007;
    let second = step(bench, &*curve, VIRTUAL_MINT, coins, Mode::ExactOut);
    let first = step(bench, &*into, USDC, second.amount_in, Mode::ExactOut);
    scene.fund(&USDC, first.amount_in);
    let route = [(&*into, first), (&*curve, second)];
    let ask = Ask {
        mode: Mode::ExactOut,
        ..Ask::EXACT_IN
    };
    let accounts = scene.market.bench.chain();
    let built = scene
        .market
        .build(&deploy, &[(&route, 10_000)], &ask, &accounts)
        .unwrap();
    let landed = land(&scene.market, &built, &built.instructions).unwrap();
    let moved = |mint: &Address| landed.outcome.token_delta(&scene.own(mint));
    assert_eq!(moved(&second.output), i128::from(coins));
    assert_eq!(moved(&USDC), -i128::from(first.amount_in));
}

/// **What the program cannot do is said, and no leg is built for it**: an
/// output pinned on a sale, another wallet paid. A leg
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
            let req = asked(&fresh, &*pool, buy, 1_000_000_000, 1_000_000_000);
            if !buy {
                let mode = Mode::ExactOut;
                assert!(matches!(
                    quote(&fresh, &*pool, &input, 1_000_000, mode, Walk::WIDEST),
                    Err(Refusal::Unsupported(_))
                ));
                assert!(matches!(
                    pool.leg(&LegReq { mode, ..req }, &chain, &clock),
                    Err(Decline::ExactOutShape(_))
                ));
            }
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
