//! **The Moonit module against the launch-curve program.**
//!
//! Every recorded curve (constant products from nothing sold to past
//! their threshold, two lines, a flat curve and an anti-snipe one) is
//! opened by the module from the bench's accounts. The module quotes,
//! builds, and the program runs what it built with a slippage of zero: a
//! quote one atom above what the program pays reverts, one atom below
//! fails the comparison. SOL is the trader's own lamports either way, and
//! what moves of them is held to the lamport by `proof::holds`: no
//! lamport leaves the payer beyond the fee, the token accounts it creates
//! and the swap's own amounts.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    created, creations, holds, is_an_error_of, is_the_venues, names, one_atom_short, quote,
    recorded, request, swap, swap_alone, to_create, trades_by_its_bytes, unaccounted, with_input,
    Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, SYSTEM_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_venue::{
    check, AccountMeta, Address, Candidate, Instruction, Leg, LegReq, Mode, Pool, Refusal, Role,
    Venue, Walk,
};
use dad_venue_moonit::accounts::{Config, CurveAccount, CurveType};
use dad_venue_moonit::price::{Curve, Shape};
use dad_venue_moonit::program::{self, CONFIG, PROGRAM};
use dad_venue_moonit::trade::{self, Amounts};
use dad_venue_moonit::{MoonitPool, MODULE};

const CASES: &str = "moonit-";

/// The program's own errors, by their numbers and the names its log gives
/// them: a trade past its limit (`SlippageOverflow`); a curve at its
/// threshold (`ThresholdReached`); a buy that takes the position to the
/// limit (`CurveLimit`); a sale of more than the curve sold
/// (`Arithmetics`); a trade that pays or costs nothing
/// (`TradeAmountTooLow`); a buy of a curve that takes buys only from the
/// venue's backend (6036, which the program's interface does not name);
/// and a buy into a token account that is not the signer's
/// (`ConstraintTokenOwner`, of the framework the program is written in).
const SLIPPAGE_OVERFLOW: u32 = 6_003;
const THRESHOLD_REACHED: u32 = 6_004;
const CURVE_LIMIT: u32 = 6_008;
const ARITHMETICS: u32 = 6_011;
const TRADE_AMOUNT_TOO_LOW: u32 = 6_014;
const ANTI_SNIPE: u32 = 6_036;
const CONSTRAINT_TOKEN_OWNER: u32 = 2_015;

/// A wallet that is not the bench's trader: the last of the bench's own.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a curve is asked for, each way: from an atom to more than
/// any recorded curve takes.
const LADDER: [u64; 10] = [
    1,
    1_000,
    1_000_000,
    100_000_007,
    10_000_000_000,
    123_456_789_012,
    10_000_000_000_000,
    1_000_000_000_000_000,
    100_000_000_000_000_000,
    u64::MAX / 4,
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

fn typed(bench: &Bench, case: &Case) -> MoonitPool {
    MoonitPool::at(pool_of(case), &bench.chain()).unwrap()
}

fn trades(bench: &Bench, case: &Case) -> bool {
    typed(bench, case).curve().trades()
}

fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(_, case, bench)| trades(bench, case))
        .collect()
}

/// Whether the module prices a trade that way, so pinned, on this curve.
fn priced_way(pool: &MoonitPool, buy: bool, mode: Mode) -> bool {
    let line = matches!(pool.curve().shape, Shape::Line { .. });
    let anti_snipe = pool.curve().kind == CurveType::FlatAntiSnipe;
    !(buy && anti_snipe || line && mode == Mode::ExactOut)
}

/// The config's fee, as the bench holds the config.
fn fee_bps(bench: &Bench) -> u16 {
    Config::decode(&bench.account(&CONFIG).unwrap().data)
        .unwrap()
        .fee_bps
}

/// The config's two wallets, as the bench holds the config.
fn fee_wallets(bench: &Bench) -> (Address, Address) {
    let config = Config::decode(&bench.account(&CONFIG).unwrap().data).unwrap();
    (config.dex_fee, config.helio_fee)
}

/// What a swap the proofs hold came to.
struct Done {
    units: u64,
    declared: u32,
}

/// **A swap at its quote, held**: asked one atom past what it pays, the
/// program refuses it with its error for that; sent, it pays the quote to
/// the atom (the coin's side on the trader's token account, the SOL side
/// in its lamports, by `holds`); the fee the quote states is what the
/// config's two wallets received; and the leg declares no less compute
/// than its instruction burnt.
fn held(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Done {
    let pool = open(bench, case);
    let what = format!("{name}: {amount} of {input}, {mode:?}");
    let quoted = quote(bench, &*pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let req = request(bench, &*pool, input, amount_in, amount_out, mode);
    one_atom_short(bench, &*pool, &req, SLIPPAGE_OVERFLOW)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
    let ran = if to_create(bench, &leg) == 0 {
        swap_alone(bench, &*pool, &req)
    } else {
        swap(bench, &*pool, &req)
    }
    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
    .ran()
    .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, &*pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let buy = *input == WRAPPED_SOL_MINT;
    let coin = ran.outcome.token_delta(if buy {
        &ran.leg.destination
    } else {
        &ran.leg.source
    });
    assert_eq!(
        coin,
        if buy {
            i128::from(amount_out)
        } else {
            -i128::from(amount_in)
        },
        "{what}: the coin"
    );
    let (dex, helio) = fee_wallets(bench);
    assert_eq!(
        ran.outcome.lamport_delta(&dex) + ran.outcome.lamport_delta(&helio),
        i128::from(quoted.fee_amount),
        "{what}: the fee"
    );
    assert_eq!(quoted.fee_mint, WRAPPED_SOL_MINT);
    let units = ran.leg_units();
    assert!(
        units <= u64::from(ran.leg.compute_units),
        "{what}: burnt {units}, declared {}",
        ran.leg.compute_units
    );
    Done {
        units,
        declared: ran.leg.compute_units,
    }
}

/// **A trade the module refuses for its depth is one the program
/// refuses**, with its own error `code`: the same trade, built for one
/// atom out, is sent all the same.
fn refused_by_both(case: &Case, fresh: &Bench, input: &Address, amount: u64, code: u32) -> String {
    let pool = open(fresh, case);
    let mut bench = fresh.clone();
    let req = request(&bench, &*pool, input, amount, 1, Mode::ExactIn);
    let sent = swap(&mut bench, &*pool, &req).expect("a leg");
    let why = sent
        .outcome
        .err()
        .unwrap_or_else(|| panic!("{input} {amount}: the module refuses and the program ran"));
    assert!(
        is_the_venues(&why, &PROGRAM, code) || (code == ARITHMETICS && panics(&why)),
        "{input} {amount}: not the program's refusal {code}: {why}"
    );
    why
}

/// Whether `why` is the program's own panic: what it answers, beside its
/// error for a trade out of its range, where the amount is past what its
/// arithmetic holds.
fn panics(why: &str) -> bool {
    why.ends_with(&format!("Program {PROGRAM} failed: SBF program panicked"))
}

/// Writes `curve_amount` into the curve's account on the bench, with SOL
/// enough on it for any sale.
fn at_amount(bench: &mut Bench, key: &Address, curve_amount: u64) {
    let mut account = bench.account(key).unwrap();
    account.data[16..24].copy_from_slice(&curve_amount.to_le_bytes());
    account.lamports = account.lamports.max(900_000_000_000);
    bench.svm.set_account(*key, account).unwrap();
}

/// A leg written by hand on the accounts the module's sale names: a trade
/// the module builds no leg for, sent to see what the program does.
fn by_hand(bench: &Bench, pool: &dyn Pool, amounts: Amounts) -> Leg {
    let base = pool.pair().base.mint;
    let req = request(bench, pool, &base, 1_000_000_000, 0, Mode::ExactIn);
    let mut leg = pool
        .leg(&req, &bench.chain(), &bench.clock())
        .expect("a sale's leg");
    leg.swap.data = trade::data(amounts).to_vec();
    leg
}

/// Sends `leg`, the trader holding `tokens` of the coin.
fn sent(bench: &Bench, pool: &dyn Pool, leg: &Leg, tokens: u64) -> Result<Ran, String> {
    let mut b = bench.clone();
    let trader = b.trader;
    b.fund(&trader, &pool.pair().base.mint, &TOKEN_PROGRAM, tokens)?;
    let creations = creations(&b, leg);
    let outcome = b.run(leg)?;
    Ok(Ran {
        leg: leg.clone(),
        outcome,
        creations,
    })
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets and in each mode, was recorded or was asked for at
/// the slot and found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named, mut complete) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{name}: read");
            if !trades(&fresh, &case) {
                complete += 1;
                continue;
            }
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let req = request(&bench, &*pool, &input, 1_000_000, 1, mode);
                    let Ok(leg) = pool.leg(&req, &bench.chain(), &bench.clock()) else {
                        continue;
                    };
                    let keys = names(&leg);
                    named += keys.len();
                    assert_eq!(
                        unaccounted(&case, &bench, keys),
                        [],
                        "{name}: wallet {who}, {mode:?}: named"
                    );
                }
            }
        }
    }
    assert_eq!(
        (read, named, complete),
        (18, 3_600, 2),
        "accounts read, accounts named, ways of a curve that does not trade"
    );
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every curve that trades; and where the module has no
/// number for the depth, the program refuses the swap with its error for
/// it: a sale that pays nothing, a buy past the curve's limit, a sale of
/// more than the curve sold.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut too_small, mut past_limit, mut past_sold, mut described) =
        (0, 0, 0, 0, 0);
    let (mut least, mut most, mut closest) = (u64::MAX, 0, u64::MAX);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            if !priced_way(&own, buy, Mode::ExactIn) {
                continue;
            }
            for amount in LADDER {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        let done = held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                        least = least.min(done.units);
                        most = most.max(done.units);
                        closest = closest.min(u64::from(done.declared) - done.units);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let curve = own.curve();
                        // A buy of more than the curve has left is out of
                        // the program's range; one of less, past its
                        // limit.
                        let net = u128::from(amount) - u128::from(amount) / 100;
                        let code = if buy && curve.bought(net).unwrap() > curve.curve_amount {
                            past_sold += 1;
                            ARITHMETICS
                        } else if buy {
                            past_limit += 1;
                            CURVE_LIMIT
                        } else if u128::from(amount) > curve.position {
                            past_sold += 1;
                            ARITHMETICS
                        } else {
                            too_small += 1;
                            TRADE_AMOUNT_TOO_LOW
                        };
                        refused_by_both(&case, &fresh, &input, amount, code);
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, quoted)) = LADDER.into_iter().skip(2).find_map(|amount| {
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .ok()
                    .map(|q| (amount, q.amount))
            }) else {
                continue;
            };
            let req = request(&fresh, &*pool, &input, amount, quoted, Mode::ExactIn);
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &fresh.chain(),
                &fresh.clock(),
            )
            .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
            described += 1;
        }
    }
    println!(
        "a swap burnt {least} to {most} compute units, {closest} under its leg at the closest"
    );
    assert_eq!(
        (ran_all, too_small, past_limit, past_sold, described),
        (78, 17, 4, 51, 14),
        "swaps to the atom, refused by both for paying nothing, for a buy past the limit, for a \
         trade past what the curve has, ways held to the descriptor"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, either way, where the module prices it; and where it has no
/// number for the depth the program refuses it.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for (input, amounts) in [
            (
                pair.quote.mint,
                [
                    1_000u64,
                    1_000_000_000,
                    123_456_789_012_345,
                    10_000_000_000_000_000,
                ],
            ),
            (pair.base.mint, [1u64, 1_000, 1_000_000, 10_000_000_000]),
        ] {
            let buy = input == pair.quote.mint;
            if !priced_way(&own, buy, Mode::ExactOut) {
                continue;
            }
            for amount in amounts {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactOut, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        held(&name, &case, &mut bench, &input, amount, Mode::ExactOut);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, u64::MAX / 4, amount, Mode::ExactOut);
                        let why = swap(&mut bench, &*pool, &req).unwrap().outcome.unwrap_err();
                        assert!(
                            is_an_error_of(&why, &PROGRAM) || panics(&why),
                            "{name} {amount}: {why}"
                        );
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
    }
    assert_eq!(
        (ran_all, refused),
        (32, 12),
        "pinned swaps to the atom, refused by both"
    );
}

/// A line's legs declare no less than the program burns on its decimal
/// arithmetic, including the two pinned-output shapes it does not price.
fn burnt_within(name: &str, ran: &Ran) {
    let units = ran.leg_units();
    assert!(
        units <= u64::from(ran.leg.compute_units),
        "{name}: burnt {units}, declared {}",
        ran.leg.compute_units
    );
}

/// The least `Δ` past which the exact integral of a line, from `from`
/// up, is more than `lamports`: the exact inverse a quote of a line's
/// buy would serve, worked by halving on the module's own integral.
fn exact_tokens_for(curve: &Curve, from: u128, lamports: u128) -> u128 {
    let Shape::Line { m2, k } = curve.shape else {
        unreachable!()
    };
    let within = |delta: u128| {
        let (num, den) = curve.line_cost(m2, k, from, delta).unwrap();
        num <= den.scale(lamports).unwrap()
    };
    let (mut lo, mut hi) = (0u128, curve.curve_amount);
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if within(mid) {
            lo = mid
        } else {
            hi = mid
        }
    }
    lo
}

/// **The program prices the line in decimals, off the exact integral**:
/// the tokens a buy with its
/// SOL pinned is paid, and the tokens a sale with its SOL pinned takes,
/// are some atoms over the exact inverse of the line's integral on some
/// trades and under it on others, so no rounding of the exact number is
/// the program's. The module reproduces the fixed-SOL buy. For a buy with
/// tokens pinned, which the module does not price, the program charges the exact integral's floor and the
/// fee on it on small buys, and a lamport less on some large ones: the
/// decimals again. Each of the three legs declares no less compute than
/// its instruction burnt.
#[test]
fn a_fixed_sol_buy_matches_the_programs_decimal_inverse_not_the_exact_line() {
    let (mut over, mut under, mut exact, mut pinned) = (0, 0, 0, (0, 0));
    for (name, case, fresh) in recorded("moonit-line") {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let curve = *own.curve();
        let pair = pool.pair();
        let mut lamports = 1u64;
        while lamports < 20_000_000_000 {
            let net = u128::from(lamports) - u128::from(lamports) / 100;
            // A buy with its SOL pinned, and a sale that pins as much.
            let req = request(&fresh, &*pool, &pair.quote.mint, lamports, 0, Mode::ExactIn);
            let mut bench = fresh.clone();
            let Ok(ran) = swap(&mut bench, &*pool, &req).unwrap().ran() else {
                break;
            };
            burnt_within(&name, &ran);
            let paid = ran.outcome.token_delta(&ran.leg.destination) as u128;
            let exact_buy = exact_tokens_for(&curve, curve.position, net);
            let gross = u128::from(lamports) + u128::from(lamports) / 100;
            let req = request(
                &fresh,
                &*pool,
                &pair.base.mint,
                u64::MAX / 8,
                lamports,
                Mode::ExactOut,
            );
            let mut bench = fresh.clone();
            let Ok(ran) = swap(&mut bench, &*pool, &req).unwrap().ran() else {
                break;
            };
            burnt_within(&name, &ran);
            let taken = (-ran.outcome.token_delta(&ran.leg.source)) as u128;
            // The least whose stretch below the position is worth the gross.
            let exact_sale = {
                let (mut lo, mut hi) = (0u128, curve.position);
                while hi - lo > 1 {
                    let mid = lo + (hi - lo) / 2;
                    if curve.below(mid).unwrap() >= gross {
                        hi = mid
                    } else {
                        lo = mid
                    }
                }
                hi
            };
            for (program, line) in [(paid, exact_buy), (taken, exact_sale)] {
                match program.cmp(&line) {
                    std::cmp::Ordering::Greater => over += 1,
                    std::cmp::Ordering::Less => under += 1,
                    std::cmp::Ordering::Equal => exact += 1,
                }
            }
            // The program's finite-precision inverse, not the integral's
            // exact inverse, is the module's answer for the buy.
            assert_eq!(
                quote(
                    &fresh,
                    &*pool,
                    &pair.quote.mint,
                    lamports,
                    Mode::ExactIn,
                    Walk::WIDEST
                )
                .unwrap()
                .amount as u128,
                paid,
                "{name}: buy with {lamports} lamports"
            );
            assert!(matches!(
                quote(
                    &fresh,
                    &*pool,
                    &pair.base.mint,
                    lamports,
                    Mode::ExactOut,
                    Walk::WIDEST
                ),
                Err(Refusal::Unsupported(_))
            ));
            // A buy with its tokens pinned: the exact floor, and its fee.
            let tokens = u64::try_from(paid).unwrap();
            let req = request(
                &fresh,
                &*pool,
                &pair.quote.mint,
                u64::MAX / 8,
                tokens,
                Mode::ExactOut,
            );
            let mut bench = fresh.clone();
            let Ok(ran) = swap(&mut bench, &*pool, &req).unwrap().ran() else {
                break;
            };
            burnt_within(&name, &ran);
            let cost = curve.above(paid).unwrap();
            let fee = cost / 100;
            let created = bench.account(&ran.leg.destination).unwrap().lamports;
            let took = -ran.outcome.lamport_delta(&bench.trader)
                - ran.outcome.fee as i128
                - i128::from(created) * i128::try_from(ran.created()).unwrap();
            let off = took - (cost + fee) as i128;
            if off == 0 {
                pinned.0 += 1;
            } else {
                println!(
                    "{name}: a pinned buy of {tokens} took {took}, the exact floor {}",
                    cost + fee
                );
                pinned.1 += 1;
            }
            lamports = lamports * 3 + 7;
        }
    }
    assert_eq!(
        (over, under, exact, pinned),
        (25, 17, 2, (18, 3)),
        "over, under, on the exact line; pinned buys at the exact floor and off it"
    );
}

/// **A leg for another wallet is declined, and the program pays only its
/// signer**: a buy whose tokens go to another wallet's account is refused
/// by the program; a sale's SOL is the signer's own lamports.
#[test]
fn the_program_pays_only_the_wallet_that_signs() {
    let mut refused = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        if typed(&fresh, &case).curve().kind == CurveType::FlatAntiSnipe {
            continue;
        }
        for input in [pair.quote.mint, pair.base.mint] {
            let req = LegReq {
                recipient: ANOTHER,
                ..request(&fresh, &*pool, &input, 1_000_000, 1, Mode::ExactIn)
            };
            assert!(
                matches!(
                    pool.leg(&req, &fresh.chain(), &fresh.clock()),
                    Err(dad_venue::Decline::Recipient(_))
                ),
                "{name}"
            );
        }
        let mut bench = fresh.clone();
        let theirs = bench
            .fund(&ANOTHER, &pair.base.mint, &TOKEN_PROGRAM, 0)
            .unwrap();
        let req = request(
            &bench,
            &*pool,
            &pair.quote.mint,
            1_000_000_000,
            0,
            Mode::ExactIn,
        );
        let mut leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
        leg.swap.accounts[1].pubkey = theirs;
        leg.token_accounts.clear();
        let why = bench.run(&leg).unwrap_err();
        assert!(
            is_the_venues(&why, &PROGRAM, CONSTRAINT_TOKEN_OWNER),
            "{name}: {why}"
        );
        refused += 1;
    }
    assert_eq!(refused, 7);
}

/// **Another wallet pays**: the fee and the trader's token account are
/// the payer's, the amounts the trader's, each way and in each mode the
/// module prices, sent beside the creation of the token account and
/// alone.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in trading() {
        let own = typed(&fresh, &case);
        let mut base = fresh.clone();
        base.payer = ANOTHER;
        let pool = open(&base, &case);
        let pair = pool.pair();
        for (input, mode, amount) in [
            (pair.quote.mint, Mode::ExactIn, 1_000_000_000u64),
            (pair.quote.mint, Mode::ExactOut, 1_000_000_000_000),
            (pair.base.mint, Mode::ExactIn, 10_000_000_000_000),
            (pair.base.mint, Mode::ExactOut, 1_000_000),
        ] {
            if !priced_way(&own, input == pair.quote.mint, mode) {
                continue;
            }
            let Ok(quoted) = quote(&base, &*pool, &input, amount, mode, Walk::WIDEST) else {
                continue;
            };
            let (amount_in, amount_out) = match mode {
                Mode::ExactIn => (amount, quoted.amount),
                Mode::ExactOut => (quoted.amount, amount),
            };
            for alone in [false, true] {
                let mut bench = base.clone();
                let req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
                let sent = if alone {
                    swap_alone(&mut bench, &*pool, &req)
                } else {
                    swap(&mut bench, &*pool, &req)
                };
                let ran = sent
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount_in, amount_out))
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 48);
}

/// **The leg's input is where it says**: another amount written at
/// `amount_in_at` is the amount traded, and the quote of that amount is
/// what the program pays; and a minimum of zero is the request's, which
/// the program takes either way.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut moved, mut zero) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for (input, amount, other) in [
            (pair.quote.mint, 1_000_000_000u64, 2_345_678_901u64),
            (pair.base.mint, 10_000_000_000_000, 12_345_678_901_234),
        ] {
            if !priced_way(&own, input == pair.quote.mint, Mode::ExactIn) {
                continue;
            }
            let (Ok(_), Ok(then)) = (
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST),
                quote(&fresh, &*pool, &input, other, Mode::ExactIn, Walk::WIDEST),
            ) else {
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
            // The same leg as built, with its minimum of zero.
            let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            let at = if input == pair.quote.mint {
                trade::TOKEN_AMOUNT_AT
            } else {
                trade::COLLATERAL_AMOUNT_AT
            };
            let at = usize::from(at);
            assert_eq!(leg.swap.data[at..at + 8], [0; 8], "{name}");
            let mut bench = fresh.clone();
            swap(&mut bench, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            zero += 1;
        }
    }
    assert_eq!((moved, zero), (14, 14));
}

/// **Where a curve stops, the program stops**: a complete curve's trades,
/// either way, are refused for its threshold; an anti-snipe curve's buys,
/// in either mode, for what it is.
#[test]
fn a_complete_curve_and_an_anti_snipe_buy_are_refused_by_both() {
    let mut refused = 0;
    // A curve that trades, whose sale's leg names every account a trade
    // does: the complete curve's is written from it.
    let (_, donor_case, donor) = trading().remove(0);
    let donor_pool = open(&donor, &donor_case);
    for (name, case, fresh) in recorded(CASES) {
        let own = typed(&fresh, &case);
        let pool = open(&fresh, &case);
        let complete = !own.curve().trades();
        let anti = own.curve().kind == CurveType::FlatAntiSnipe;
        if !complete && !anti {
            continue;
        }
        let mut tries = vec![
            Amounts::BuyExactIn {
                lamports: 1_000_000_000,
                min_tokens: 0,
            },
            Amounts::BuyExactOut {
                tokens: 1_000_000_000_000,
                max_lamports: 1_000_000_000_000,
            },
        ];
        if complete {
            tries.push(Amounts::SellExactIn {
                tokens: 1_000_000_000_000,
                min_lamports: 0,
            });
            tries.push(Amounts::SellExactOut {
                lamports: 1_000,
                max_tokens: u64::MAX / 8,
            });
        }
        let pair = pool.pair();
        for amounts in tries {
            let buy = matches!(
                amounts,
                Amounts::BuyExactIn { .. } | Amounts::BuyExactOut { .. }
            );
            let input = if buy { pair.quote.mint } else { pair.base.mint };
            let mode = if matches!(
                amounts,
                Amounts::BuyExactIn { .. } | Amounts::SellExactIn { .. }
            ) {
                Mode::ExactIn
            } else {
                Mode::ExactOut
            };
            assert!(
                matches!(
                    quote(&fresh, &*pool, &input, 1_000_000, mode, Walk::WIDEST),
                    Err(Refusal::Inactive(_) | Refusal::Unsupported(_))
                ),
                "{name}"
            );
            // The module builds no leg; the trade written by hand, on the
            // accounts its sale names, is refused.
            let leg = if complete {
                let mut leg = by_hand(&donor, &*donor_pool, amounts);
                rename(&mut leg, &fresh, &own);
                leg
            } else {
                by_hand(&fresh, &*pool, amounts)
            };
            let why = sent(&fresh, &*pool, &leg, u64::MAX / 8).unwrap_err();
            let code = if complete {
                THRESHOLD_REACHED
            } else {
                ANTI_SNIPE
            };
            assert!(is_the_venues(&why, &PROGRAM, code), "{name}: {why}");
            refused += 1;
        }
    }
    assert_eq!(refused, 6);
}

/// Points a leg written for another curve at `own`, on `bench`.
fn rename(leg: &mut Leg, bench: &Bench, own: &MoonitPool) {
    let key = own.key();
    let mint = own.state().mint;
    let ata = dad_token::pda::ata(&bench.trader, &TOKEN_PROGRAM, &mint).unwrap();
    leg.swap.accounts[1].pubkey = ata;
    leg.swap.accounts[2].pubkey = key;
    leg.swap.accounts[3].pubkey = program::curve_token_account(&key, &mint).unwrap();
    leg.swap.accounts[6].pubkey = mint;
    leg.source = ata;
    leg.token_accounts[0].address = ata;
    leg.token_accounts[0].mint = mint;
}

/// **The edges of a curve are the program's**, on written states of the
/// recorded curves: the last position each trades at by its threshold
/// (a small sale and a small buy run there, and are refused an atom of
/// position past it); a pinned buy that leaves the position an atom under
/// the limit runs and one that reaches it is refused, as the module
/// quotes the one and refuses the other; and a sale of all the curve sold
/// runs, one atom more is refused. On a line the module stops before the
/// program does, which still trades there.
#[test]
fn the_edges_of_a_curve_are_the_programs() {
    let mut edges = Vec::new();
    let mut held_bytes = 0;
    for (name, case, fresh) in trading() {
        let key = pool_of(&case);
        let own = typed(&fresh, &case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let curve = *own.curve();
        let supply = u64::try_from(curve.supply).unwrap();
        let at = |p: u64| {
            let mut bench = fresh.clone();
            at_amount(&mut bench, &key, supply - p);
            bench
        };
        // The program's edge, by halving on a small sale.
        let sale = |bench: &Bench, p: u64| {
            let amounts = Amounts::SellExactIn {
                tokens: p.min(1_000_000_000_000),
                min_lamports: 0,
            };
            sent(bench, &*pool, &by_hand(&fresh, &*pool, amounts), p)
        };
        let buy = |bench: &Bench| {
            let amounts = Amounts::BuyExactIn {
                lamports: 1_000_000,
                min_tokens: 0,
            };
            sent(bench, &*pool, &by_hand(&fresh, &*pool, amounts), 0)
        };
        let module_trades = |bench: &Bench| {
            MoonitPool::at(key, &bench.chain())
                .unwrap()
                .curve()
                .trades()
        };
        if curve.kind != CurveType::FlatAntiSnipe {
            let (mut lo, mut hi) = (u64::try_from(curve.position).unwrap(), supply / 100 * 99);
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if sale(&at(mid), mid).is_ok() {
                    lo = mid
                } else {
                    hi = mid
                }
            }
            let (last, past) = (at(lo), at(hi));
            assert!(buy(&last).is_ok() && sale(&last, lo).is_ok(), "{name}");
            for why in [buy(&past).unwrap_err(), sale(&past, hi).unwrap_err()] {
                assert!(
                    is_the_venues(&why, &PROGRAM, THRESHOLD_REACHED),
                    "{name}: {why}"
                );
            }
            // The module's edge: the program's, or before it on a line.
            let mut module = lo;
            while !module_trades(&at(module)) {
                module -= (module - u64::try_from(curve.position).unwrap())
                    .div_ceil(2)
                    .max(1);
            }
            let (mut m_lo, mut m_hi) = (module, hi);
            while m_hi - m_lo > 1 {
                let mid = m_lo + (m_hi - m_lo) / 2;
                if module_trades(&at(mid)) {
                    m_lo = mid
                } else {
                    m_hi = mid
                }
            }
            edges.push((name.clone(), lo - m_lo));
            // The bytes of each written state say what the module does:
            // the last position it trades at trades, the next is stopped.
            for (position, trades) in [(m_lo, true), (m_lo + 1, false)] {
                let written = at(position);
                let opened = MODULE
                    .open(&Candidate::account(key), &written.chain())
                    .unwrap();
                trades_by_its_bytes(
                    &MODULE,
                    &written,
                    &*opened,
                    trades,
                    &format!("{name} {position}"),
                )
                .unwrap_or_else(|why| panic!("{why}"));
                held_bytes += 1;
            }
        }
        // The limit.
        let room = u64::try_from(curve.limit() - curve.position).unwrap();
        for (tokens, runs) in [(room - 1, true), (room, false)] {
            let quoted = quote(
                &fresh,
                &*pool,
                &pair.quote.mint,
                tokens,
                Mode::ExactOut,
                Walk::WIDEST,
            );
            let amounts = Amounts::BuyExactOut {
                tokens,
                max_lamports: 90_000_000_000_000,
            };
            let ran = sent(&fresh, &*pool, &by_hand(&fresh, &*pool, amounts), 0);
            if curve.kind == CurveType::FlatAntiSnipe {
                assert!(is_the_venues(&ran.unwrap_err(), &PROGRAM, ANTI_SNIPE));
                continue;
            }
            assert_eq!(ran.is_ok(), runs, "{name}: {tokens} of {room}");
            if !runs {
                assert!(is_the_venues(&ran.unwrap_err(), &PROGRAM, CURVE_LIMIT));
            }
            let line = matches!(curve.shape, Shape::Line { .. });
            assert_eq!(quoted.is_ok(), runs && !line, "{name}: {tokens}");
        }
        // All the curve sold.
        let sold = u64::try_from(curve.position).unwrap();
        if sold > 0 {
            for (tokens, runs) in [(sold, true), (sold + 1, false)] {
                let amounts = Amounts::SellExactIn {
                    tokens,
                    min_lamports: 0,
                };
                let ran = sent(&fresh, &*pool, &by_hand(&fresh, &*pool, amounts), tokens);
                assert_eq!(ran.is_ok(), runs, "{name}: a sale of {tokens}");
                if !runs {
                    let why = ran.unwrap_err();
                    assert!(is_the_venues(&why, &PROGRAM, ARITHMETICS), "{name}: {why}");
                }
                assert_eq!(
                    quote(
                        &fresh,
                        &*pool,
                        &pair.base.mint,
                        tokens,
                        Mode::ExactIn,
                        Walk::WIDEST
                    )
                    .is_ok(),
                    runs,
                    "{name}: {tokens}"
                );
            }
        }
    }
    assert_eq!(held_bytes, 14, "written states held by their bytes");
    // How far before the program's edge the module's is, in atoms of
    // position: none but on a line.
    assert_eq!(
        edges,
        [
            ("moonit-flat".to_string(), 0),
            ("moonit-line".to_string(), 259_688_690),
            ("moonit-line-short".to_string(), 257_522_243),
            ("moonit-near-complete".to_string(), 0),
            ("moonit-product".to_string(), 0),
            ("moonit-unsold".to_string(), 0),
            ("moonit-young".to_string(), 0),
        ]
    );
}

/// **A migrated curve is not on chain, and the module says so**: the
/// program's migration, run on the complete curve by its two authorities,
/// pays the curve's SOL and tokens to the migration authority and closes
/// the curve's account and its token account; it names no pool. The
/// coin's curve, derived from the coin, then opens `absent`.
#[test]
fn a_migrated_curve_is_closed_and_opens_absent() {
    let (name, case, fresh) = recorded("moonit-complete").remove(0);
    let key = pool_of(&case);
    let own = typed(&fresh, &case);
    let mint = own.state().mint;
    let at = |s: &str| -> Address { s.parse().unwrap() };
    let config = Config::decode(&fresh.account(&CONFIG).unwrap().data).unwrap();
    let data = fresh.account(&CONFIG).unwrap().data;
    let authority = |at: usize| Address::try_from(&data[at..at + 32]).unwrap();
    let (migration, backend) = (authority(8), authority(40));
    assert_eq!(
        migration,
        at("8Hb9reSMvgXPRpxbxpytiSLMJKwW6CZAZqbhKDPr5ji6")
    );
    let curve_tokens = program::curve_token_account(&key, &mint).unwrap();
    let migrate = Instruction {
        program_id: PROGRAM,
        accounts: vec![
            AccountMeta::new_readonly(backend, true),
            AccountMeta::new(migration, true),
            AccountMeta::new(key, false),
            AccountMeta::new(curve_tokens, false),
            AccountMeta::new(
                dad_token::pda::ata(&migration, &TOKEN_PROGRAM, &mint).unwrap(),
                false,
            ),
            AccountMeta::new(mint, false),
            AccountMeta::new(config.dex_fee, false),
            AccountMeta::new(config.helio_fee, false),
            AccountMeta::new_readonly(CONFIG, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
            AccountMeta::new_readonly(ASSOCIATED_TOKEN_PROGRAM, false),
        ],
        // `migrate_funds`: the name alone.
        data: vec![42, 229, 10, 231, 189, 62, 193, 174],
    };
    let mut bench = fresh.clone();
    let held = bench.account(&key).unwrap().lamports;
    let before = bench.account(&migration).unwrap().lamports;
    bench
        .send(&[migrate])
        .unwrap_or_else(|why| panic!("{name}: {why}"));
    assert!(bench.account(&key).is_none(), "{name}: the curve is closed");
    assert!(
        bench.account(&curve_tokens).is_none(),
        "{name}: its tokens' account too"
    );
    assert!(bench.account(&migration).unwrap().lamports > before + held / 2);
    let derived = MODULE.derive(&mint);
    assert_eq!(derived, [Candidate::of_mint(key, mint)]);
    assert_eq!(
        MODULE
            .open(&derived[0], &bench.chain())
            .map(|pool| pool.key()),
        Err(Refusal::Absent(key))
    );
}

/// **The module derives every recorded coin's curve**, and each opens from
/// its coin alone as the curve its account is.
#[test]
fn a_coins_curve_is_derived_from_the_coin() {
    let mut derived = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let mint = CurveAccount::decode(&case.accounts[&key].data)
            .unwrap()
            .mint;
        let found = MODULE.derive(&mint);
        assert_eq!(found, [Candidate::of_mint(key, mint)], "{name}");
        assert_eq!(MODULE.open(&found[0], &fresh.chain()).unwrap().key(), key);
        derived += 1;
    }
    assert_eq!(derived, 9);
}

/// **A small trade is paid its spot answer by the program**, to the bound
/// the module's page states: a ten-thousandth of what a curve holds of
/// SOL, and its worth in the coin, each way on every curve that prices
/// that way, is quoted its answer less what the curve's slope takes of it
/// (a part in a thousand at most) and never more than the answer and the
/// stated rounding; the program pays the quote, and refuses the trade
/// asked for an atom more than the answer and that rounding.
#[test]
fn a_small_trade_is_paid_its_spot_answer_by_the_program() {
    use dad_conformance::spot::{at_spot, paid, refuses_more};
    let mut trades = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let sol = (fresh.account(&pool_of(&case)).unwrap().lamports / 10_000).max(1_000_000);
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            if !priced_way(&own, buy, Mode::ExactIn) {
                continue;
            }
            let amount = if buy {
                sol
            } else {
                at_spot(&fresh, &*pool, &pair.quote.mint, sol, Mode::ExactIn)
                    .unwrap_or(1_000_000_000_000)
            };
            let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            let worth = at_spot(&fresh, &*pool, &input, amount, Mode::ExactIn).unwrap();
            // What a lamport buys at the curve's price before its fee, the
            // config's.
            let keep = u128::from(10_000 - fee_bps(&fresh));
            let rounding = if buy {
                let atom = at_spot(&fresh, &*pool, &input, 1, Mode::ExactIn).unwrap();
                u64::try_from((u128::from(atom) * 10_000).div_ceil(keep)).unwrap()
            } else {
                u64::from(matches!(own.curve().shape, Shape::Product { .. }))
            };
            assert!(quoted.amount <= worth + rounding, "{name}: {amount}");
            assert!(
                u128::from(worth - quoted.amount.min(worth)) * 1_000 <= u128::from(worth),
                "{name}: {amount} quoted {} and worth {worth}",
                quoted.amount
            );
            let mut after = fresh.clone();
            paid(&mut after, &case, &*pool, &input, amount)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            refuses_more(&fresh, &*pool, &input, amount, worth + rounding + 1)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            trades += 1;
        }
    }
    assert_eq!(trades, 14);
}

/// **The builds and the images**: the venue's program in every case is
/// the build the module's `proved` lists, deployed no later than the
/// case's slot, as long on chain as the module declares, and the module
/// lists no other.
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
            .expect("the venue's program");
        cases_ran.insert((ran.sha256, ran.deployed_slot));
        assert!(
            info.proved.iter().any(|build| build.program == info.program
                && build.sha256 == ran.sha256
                && build.deployed_slot == ran.deployed_slot),
            "{name}: deployed at {} with SHA-256 {} is not in `proved`",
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
    assert_eq!(images, 36, "images held to the chain's");
    assert_eq!((info.proved.len(), cases_ran.len()), (1, 1));
}

/// **The program widens a trade's limit by the slippage its data
/// carries**, so a leg writes none there: a buy asked for a hundredth more
/// than it pays runs with a slippage of 100 basis points and is refused
/// with none; a pinned buy allowed a hundredth less than it takes, the
/// same; and a sale asked for a hundredth more than it pays, the same.
#[test]
fn the_program_widens_a_limit_by_the_slippage_its_data_carries() {
    let mut held_both = 0;
    for (name, case, fresh) in recorded("moonit-product") {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let buy = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            1_000_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let pinned = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            1_000_000_000_000_000,
            Mode::ExactOut,
            Walk::WIDEST,
        )
        .unwrap();
        let sale = quote(
            &fresh,
            &*pool,
            &pair.base.mint,
            1_000_000_000_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        for (amounts, tokens) in [
            (
                Amounts::BuyExactIn {
                    lamports: 1_000_000_000,
                    min_tokens: buy.amount / 99 * 100,
                },
                0,
            ),
            (
                Amounts::BuyExactOut {
                    tokens: 1_000_000_000_000_000,
                    max_lamports: pinned.amount * 100 / 101 + 2,
                },
                0,
            ),
            (
                Amounts::SellExactIn {
                    tokens: 1_000_000_000_000_000,
                    min_lamports: sale.amount / 99 * 100,
                },
                1_000_000_000_000_000,
            ),
        ] {
            let leg = by_hand(&fresh, &*pool, amounts);
            let why = sent(&fresh, &*pool, &leg, tokens).unwrap_err();
            assert!(
                is_the_venues(&why, &PROGRAM, SLIPPAGE_OVERFLOW),
                "{name}: {why}"
            );
            let mut widened = leg.clone();
            widened.swap.data[usize::from(trade::SLIPPAGE_AT)..]
                .copy_from_slice(&100u64.to_le_bytes());
            sent(&fresh, &*pool, &widened, tokens).unwrap_or_else(|why| panic!("{name}: {why}"));
            held_both += 1;
        }
    }
    assert_eq!(held_both, 3);
}

/// **The program makes the trader's token account inside a buy where it
/// is missing**, at the trader's cost: the leg lists it for the assembler
/// to make first, and a buy sent with nothing beside it and the account
/// missing runs all the same, its rent taken from the trader beside the
/// buy's SOL.
#[test]
fn a_buy_into_a_missing_token_account_makes_it_at_the_traders_cost() {
    let mut made = 0;
    for (name, case, fresh) in trading() {
        let own = typed(&fresh, &case);
        if !priced_way(&own, true, Mode::ExactIn) {
            continue;
        }
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let quoted = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            1_000_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let req = request(
            &fresh,
            &*pool,
            &pair.quote.mint,
            1_000_000_000,
            quoted.amount,
            Mode::ExactIn,
        );
        let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
        let account = leg.token_accounts[0].address;
        assert!(fresh.account(&account).is_none(), "{name}");
        let mut bench = fresh.clone();
        let ran = bench
            .run_alone(&leg)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let rent = bench.account(&account).unwrap().lamports;
        assert_eq!(
            ran.token_delta(&account),
            i128::from(quoted.amount),
            "{name}"
        );
        assert_eq!(
            -ran.lamport_delta(&bench.trader),
            i128::from(1_000_000_000 + rent + ran.fee),
            "{name}"
        );
        made += 1;
    }
    assert_eq!(made, 7);
}

/// **A buy into a token account's address funded beforehand.** Anyone
/// can send lamports to an address: what is there is then an account of
/// the System program with lamports and no data, which the program takes
/// for a missing account and creates over. On every curve the module
/// prices a buy on, the trader's token account of the coin holding a
/// lamport, exactly its rent, or a million lamports more, by a trader
/// that pays and with another payer:
///
/// - sent as the bench sends a leg, the account created beside it, the
///   transaction counts the account among the ones it creates, the buy
///   pays its quote, and everything a swap is held to holds: the payer
///   gives the fee and what the address lacks of its rent, and a trader
///   who is not the payer its SOL only;
/// - sent with nothing beside it, the program creates the account itself
///   over the lamports, and takes from the trader what they lack of the
///   rent, beside the buy's SOL: that is the leg's list of token accounts
///   for the assembler to create first.
///
/// The contract's check of an address of lamports alone
/// (`check::funded`) holds each leg, for its payer and another: the leg
/// declares no creation there that the lamports pay.
///
/// A sale has nothing to create: it takes the coin from the trader's
/// account, which holds it, and pays SOL into the trader's wallet.
#[test]
fn a_buy_into_an_address_funded_beforehand_creates_the_account_at_what_it_lacks() {
    let (mut beside, mut alone) = (0, 0);
    let mut checked = check::FundedHeld::default();
    let spend = 1_000_000_000;
    for (name, case, fresh) in trading() {
        let own = typed(&fresh, &case);
        if !priced_way(&own, true, Mode::ExactIn) {
            continue;
        }
        let pool = open(&fresh, &case);
        let coin = pool.pair().base.mint;
        let quoted = quote(
            &fresh,
            &*pool,
            &WRAPPED_SOL_MINT,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let account = dad_token::pda::ata(&fresh.trader, &TOKEN_PROGRAM, &coin).unwrap();
        assert!(fresh.account(&account).is_none(), "{name}");
        let rent = fresh.svm.minimum_balance_for_rent_exemption(165);
        for payer in [fresh.trader, ANOTHER] {
            for funded in [1, rent, rent + 1_000_000] {
                let what = format!("{name}: {funded} lamports at the account, paid by {payer}");
                let mut bench = fresh.clone();
                bench.payer = payer;
                bench
                    .svm
                    .set_account(
                        account,
                        solana_account::Account {
                            lamports: funded,
                            data: Vec::new(),
                            owner: SYSTEM_PROGRAM,
                            executable: false,
                            rent_epoch: u64::MAX,
                        },
                    )
                    .unwrap();
                let lacks = rent.saturating_sub(funded);
                let req = request(
                    &bench,
                    &*pool,
                    &WRAPPED_SOL_MINT,
                    spend,
                    quoted.amount,
                    Mode::ExactIn,
                );
                let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                assert_eq!(
                    (leg.payer_rent, leg.token_accounts[0].address),
                    (0, account)
                );
                let found = check::funded(&*pool, &req, &wallet(3), &bench.chain(), &bench.clock())
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                checked.addresses += found.addresses;
                checked.created += found.created;
                let mut by_itself = bench.clone();
                let sent = swap(&mut bench, &*pool, &req).unwrap();
                assert_eq!(created(&sent.creations), 1, "{what}: the accounts created");
                let ran = sent.ran().unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (spend, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    ran.outcome.token_delta(&account),
                    i128::from(quoted.amount),
                    "{what}"
                );
                beside += 1;
                // Alone: the program creates it, at the trader's cost.
                let ran = by_itself
                    .run_alone(&leg)
                    .unwrap_or_else(|why| panic!("{what}, alone: {why}"));
                let fee = if payer == fresh.trader { ran.fee } else { 0 };
                assert_eq!(
                    -ran.lamport_delta(&fresh.trader),
                    i128::from(spend + lacks + fee),
                    "{what}, alone: the trader"
                );
                let made = by_itself.account(&account).unwrap();
                assert_eq!(
                    (made.owner, made.lamports),
                    (TOKEN_PROGRAM, rent.max(funded)),
                    "{what}, alone"
                );
                alone += 1;
            }
        }
    }
    assert_eq!(
        (beside, alone),
        (42, 42),
        "buys into a funded address, beside its creation and alone"
    );
    assert_eq!(
        (checked.addresses, checked.created),
        (252, 0),
        "addresses of lamports alone held by the contract's check, of which the leg declares a \
         creation at"
    );
}

/// **The bytes of a curve the program reads are the ones the module
/// reads**: an account cut to 84 bytes trades as the whole one does and
/// opens; cut to 83, the program refuses its trades
/// (`AccountDidNotDeserialize`, of its framework) and the module does
/// not open it. What the program reads past the fields of its interface,
/// the two bytes from 82, changes no trade: written as nothing, all ones
/// or another byte, the same buy and sale pay the same.
#[test]
fn a_curve_shorter_than_the_program_reads_is_refused_by_both() {
    const DID_NOT_DESERIALIZE: u32 = 3_003;
    let mut held_cuts = 0;
    for (name, case, fresh) in trading() {
        let own = typed(&fresh, &case);
        if !priced_way(&own, true, Mode::ExactIn) {
            continue;
        }
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let buy = Amounts::BuyExactIn {
            lamports: 1_000_000_007,
            min_tokens: 0,
        };
        let leg = by_hand(&fresh, &*pool, buy);
        let whole = sent(&fresh, &*pool, &leg, 0).unwrap();
        let paid = |ran: &Ran| ran.outcome.token_delta(&ran.leg.destination);
        for (len, fill) in [
            (84usize, None),
            (409, Some(0u8)),
            (409, Some(0xff)),
            (409, Some(0x5a)),
        ] {
            let mut bench = fresh.clone();
            let mut account = bench.account(&key).unwrap();
            account.data.truncate(len.min(account.data.len()));
            if let Some(byte) = fill {
                account.data[82..].iter_mut().for_each(|b| *b = byte);
            }
            bench.svm.set_account(key, account).unwrap();
            let ran = sent(&bench, &*pool, &leg, 0).unwrap_or_else(|why| panic!("{name}: {why}"));
            assert_eq!(paid(&ran), paid(&whole), "{name}: {len} {fill:?}");
            assert!(MODULE
                .open(&Candidate::account(key), &bench.chain())
                .is_ok());
            held_cuts += 1;
        }
        let mut bench = fresh.clone();
        let mut account = bench.account(&key).unwrap();
        account.data.truncate(83);
        bench.svm.set_account(key, account).unwrap();
        let why = sent(&bench, &*pool, &leg, 0).unwrap_err();
        assert!(
            is_the_venues(&why, &PROGRAM, DID_NOT_DESERIALIZE),
            "{name}: {why}"
        );
        assert!(matches!(
            MODULE.open(&Candidate::account(key), &bench.chain()),
            Err(Refusal::Degenerate(_))
        ));
        let _ = pair;
        held_cuts += 1;
    }
    assert_eq!(held_cuts, 35);
}

/// **A flat curve or a line of other places than nine, or of another
/// supply than a billion tokens, is not opened, and the program prices it
/// otherwise than at nine places**, on written states of the recorded
/// curves that the config allows (six to nine places, 10⁷ to 10⁹
/// tokens):
///
/// - the flat curve at seven places, 10⁷ tokens, a threshold of 500 SOL:
///   a buy of a lamport is paid 97 atoms, where the price per atom of
///   nine places (`⌊net · 10²⁸ / P⌋`) would say 98;
/// - the flat curve at nine places and 123,456,780 tokens, a threshold of
///   25 SOL, a ten-thousandth sold: a sale pinning 27,343 lamports burns
///   more than the 33,000 units a flat curve's sale is declared at.
///
/// On each, and at six and eight places and on the lines and the
/// anti-snipe curve, the module refuses to open the curve
/// (`unsupported`).
#[test]
fn a_curve_of_other_places_or_another_supply_is_not_opened() {
    let mut refused = 0;
    let write =
        |fresh: &Bench, key: &Address, supply: u64, places: u8, threshold: u64, sold: u64| {
            let mut bench = fresh.clone();
            let mut account = bench.account(key).unwrap();
            account.data[8..16].copy_from_slice(&supply.to_le_bytes());
            account.data[16..24].copy_from_slice(&(supply - sold).to_le_bytes());
            account.data[56] = places;
            account.data[59..67].copy_from_slice(&threshold.to_le_bytes());
            account.lamports = account.lamports.max(900_000_000_000);
            let mint = CurveAccount::decode(&account.data).unwrap().mint;
            bench.svm.set_account(*key, account).unwrap();
            let mut held = bench.account(&mint).unwrap();
            held.data[36..44].copy_from_slice(&supply.to_le_bytes());
            held.data[44] = places;
            bench.svm.set_account(mint, held).unwrap();
            let tokens = program::curve_token_account(key, &mint).unwrap();
            let mut vault = bench.account(&tokens).unwrap();
            vault.data[64..72].copy_from_slice(&(supply - sold).to_le_bytes());
            bench.svm.set_account(tokens, vault).unwrap();
            bench
        };
    for (name, case, fresh) in recorded("moonit-") {
        let own = typed(&fresh, &case);
        if matches!(own.curve().shape, Shape::Product { .. }) {
            continue;
        }
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let states = [
            (10_000_000u64 * 10_000_000, 7u8, 500_000_000_000u64),
            (10_000_000 * 1_000_000, 6, own.state().marketcap_threshold),
            (123_456_780 * 1_000_000_000, 9, 25_000_000_000),
            (
                1_000_000_000 * 100_000_000,
                8,
                own.state().marketcap_threshold,
            ),
        ];
        for (supply, places, threshold) in states {
            let bench = write(&fresh, &key, supply, places, threshold, supply / 10_000);
            assert!(
                matches!(
                    MODULE.open(&Candidate::account(key), &bench.chain()),
                    Err(Refusal::Unsupported(_))
                ),
                "{name}: {supply} at {places} places"
            );
            refused += 1;
            if name != "moonit-flat" {
                continue;
            }
            if places == 7 {
                // What a lamport buys on the program, and at nine places.
                let buy = Amounts::BuyExactIn {
                    lamports: 1,
                    min_tokens: 0,
                };
                let ran = sent(&bench, &*pool, &by_hand(&fresh, &*pool, buy), 0).unwrap();
                let price =
                    dad_venue_moonit::price::flat_price(u128::from(supply), u128::from(threshold))
                        .unwrap();
                // A lamport of net at nine places: `⌊10²⁸ / P⌋` atoms.
                let nine = dad_venue_moonit::price::DECIMAL_SCALE / price;
                assert_eq!(
                    (
                        ran.outcome.token_delta(&ran.leg.swap.accounts[1].pubkey),
                        nine
                    ),
                    (97, 98),
                    "{name}: a lamport's buy at seven places"
                );
            }
            if places == 9 {
                let sale = Amounts::SellExactOut {
                    lamports: 27_343,
                    max_tokens: u64::MAX / 8,
                };
                let ran =
                    sent(&bench, &*pool, &by_hand(&fresh, &*pool, sale), u64::MAX / 8).unwrap();
                assert!(
                    ran.leg_units() > 33_000,
                    "{name}: burnt {}",
                    ran.leg_units()
                );
            }
        }
    }
    assert_eq!(refused, 16);
}

/// **A leg declares no less compute than its instruction burns at the
/// thresholds and slopes the config allows**, on written states of the
/// recorded flat, anti-snipe and line curves at nine places and a
/// billion tokens: thresholds of 25, 345 and 500 SOL (and a line's
/// `coef_b` of 10, 25 and 80), a ten-thousandth sold, each way and in
/// each mode, priced or not, at the amounts whose numbers burnt the most
/// in a wider sweep. Every leg the module builds there declares at least
/// what its instruction burnt.
#[test]
fn a_leg_declares_no_less_than_it_burns_at_the_thresholds_the_config_allows() {
    let mut legs = 0;
    for (name, case, fresh) in recorded("moonit-") {
        let own = typed(&fresh, &case);
        if matches!(own.curve().shape, Shape::Product { .. }) || !own.curve().trades() {
            continue;
        }
        let key = pool_of(&case);
        let line = matches!(own.curve().shape, Shape::Line { .. });
        let slopes: &[u32] = if line { &[10, 25, 80] } else { &[25] };
        for threshold in [25_000_000_000u64, 345_000_000_000, 500_000_000_000] {
            for &coef_b in slopes {
                let mut bench = fresh.clone();
                let mut account = bench.account(&key).unwrap();
                let supply = 1_000_000_000_000_000_000u64;
                account.data[16..24].copy_from_slice(&(supply - supply / 10_000).to_le_bytes());
                account.data[59..67].copy_from_slice(&threshold.to_le_bytes());
                account.data[76..80].copy_from_slice(&coef_b.to_le_bytes());
                account.lamports = account.lamports.max(900_000_000_000);
                bench.svm.set_account(key, account).unwrap();
                let Ok(pool) = MODULE.open(&Candidate::account(key), &bench.chain()) else {
                    continue;
                };
                let pair = pool.pair();
                for (input, mode, amounts) in [
                    (
                        pair.quote.mint,
                        Mode::ExactIn,
                        [1_093u64, 5_468, 1_000_000_007],
                    ),
                    (
                        pair.quote.mint,
                        Mode::ExactOut,
                        [6_675_720_214_843, 834_465_026_855_468, 1_000_000_000],
                    ),
                    (
                        pair.base.mint,
                        Mode::ExactIn,
                        [6_675_720_214_843, 1_335_144_042_968, 1_000_000_000],
                    ),
                    (pair.base.mint, Mode::ExactOut, [1_093, 5_468, 27_343]),
                ] {
                    for amount in amounts {
                        let (amount_in, amount_out) = match mode {
                            Mode::ExactIn => (amount, 0),
                            Mode::ExactOut => (u64::MAX / 8, amount),
                        };
                        let mut b = bench.clone();
                        let req = request(&b, &*pool, &input, amount_in, amount_out, mode);
                        let Ok(sent) = swap(&mut b, &*pool, &req) else {
                            continue;
                        };
                        let Ok(ran) = sent.ran() else {
                            continue;
                        };
                        burnt_within(
                            &format!("{name} {threshold} {coef_b} {amount} {mode:?}"),
                            &ran,
                        );
                        legs += 1;
                    }
                }
            }
        }
    }
    assert_eq!(legs, 246);
}

/// **The second constant product is priced as its program trades it**, on
/// written states: the four recorded constant products (nothing sold to
/// 78.2 % sold) written with the second type, whose reserves the module
/// takes as 1.06 · 10¹⁸ atoms and 14 SOL. No curve of the type is on
/// chain. Each way and in each mode, over sizes from a thousand lamports
/// and a billion atoms up, every trade the module prices is paid its
/// quote to the atom, asked an atom past its limit and refused, its fee
/// what the config's two wallets received; and every buy the module
/// refuses for depth, the program refuses.
#[test]
fn the_second_constant_product_is_paid_its_quote_to_the_atom() {
    let (mut paid, mut refused) = (0, 0);
    for (name, case, fresh) in recorded("moonit-") {
        let own = typed(&fresh, &case);
        if own.curve().kind != CurveType::ConstantProductV1 || !own.curve().trades() {
            continue;
        }
        let key = pool_of(&case);
        let mut bench = fresh.clone();
        let mut account = bench.account(&key).unwrap();
        account.data[58] = 2;
        bench.svm.set_account(key, account).unwrap();
        let second = typed(&bench, &case);
        assert_eq!(second.curve().kind, CurveType::ConstantProductV2, "{name}");
        let pool = open(&bench, &case);
        let pair = pool.pair();
        for (input, mode, amounts) in [
            (
                pair.quote.mint,
                Mode::ExactIn,
                [1_000u64, 100_000_007, 10_000_000_000, 123_456_789_012],
            ),
            (
                pair.quote.mint,
                Mode::ExactOut,
                [
                    1_000_000_000,
                    123_456_789_012_345,
                    10_000_000_000_000_000,
                    100_000_000_000_000_000,
                ],
            ),
            (
                pair.base.mint,
                Mode::ExactIn,
                [
                    1_000_000_000,
                    123_456_789_012_345,
                    10_000_000_000_000_000,
                    100_000_000_000_000_000,
                ],
            ),
            (
                pair.base.mint,
                Mode::ExactOut,
                [1_000, 1_000_000, 100_000_000, 10_000_000_000],
            ),
        ] {
            for amount in amounts {
                match quote(&bench, &*pool, &input, amount, mode, Walk::WIDEST) {
                    Ok(_) => {
                        let mut b = bench.clone();
                        held(&name, &case, &mut b, &input, amount, mode);
                        paid += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let mut b = bench.clone();
                        let req = match mode {
                            Mode::ExactIn => request(&b, &*pool, &input, amount, 1, mode),
                            Mode::ExactOut => {
                                request(&b, &*pool, &input, u64::MAX / 8, amount, mode)
                            }
                        };
                        let why = swap(&mut b, &*pool, &req).unwrap().outcome.unwrap_err();
                        assert!(
                            is_an_error_of(&why, &PROGRAM) || panics(&why),
                            "{name} {amount} {mode:?}: {why}"
                        );
                        refused += 1;
                    }
                    Err(other) => panic!("{name} {amount} {mode:?}: {other}"),
                }
            }
        }
    }
    assert_eq!(
        (paid, refused),
        (46, 18),
        "paid to the atom, refused by both"
    );
}
