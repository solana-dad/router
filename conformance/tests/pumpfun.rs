//! **The Pump.fun module against Pump.fun's programs.**
//!
//! Every recorded curve (quoted in SOL and in a token, a mayhem coin, a
//! curve with a creator rate of its own, one near its last token and one
//! complete) is opened by the module from the bench's accounts. The module
//! quotes, builds, and the program runs what it built with a slippage of
//! zero: a quote one atom above what the program pays reverts, one atom
//! below fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, Chain, Without, WALLETS};
use dad_conformance::proof::{
    self, burns_what_is_declared, creations, is_an_error_of, is_the_venues, lamports_beyond,
    moves_what_the_leg_says, names, one_atom_short, quote, recorded, request, short_by_an_atom,
    swap, unaccounted, venue_refuses, with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::{
    is_token_program, ASSOCIATED_TOKEN_PROGRAM, RENT_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM,
    TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_token::compute;
use dad_token::rent::NoRate;
use dad_venue::{
    check, Accounts, Address, Decline, Held, Kept, Leg, LegReq, Mode, Pool, Query, Refusal, Role,
    Side, Venue, Walk,
};
use dad_venue_pumpfun::accounts::{BondingCurve, Global};
use dad_venue_pumpfun::frame::{Closure, State};
use dad_venue_pumpfun::{program, trade, CreatorRate, Curve, ACCUMULATOR_LEN, MODULE};

const CASES: &str = "pumpfun-";

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The program's own errors for a trade past its limit, by their numbers
/// and the names its log gives them: an exact-in buy that would deliver
/// fewer tokens than its minimum (`BuySlippageBelowMinTokensOut`), a
/// pinned buy that would take more than its maximum
/// (`TooMuchSolRequired`), a sale that would pay less than its minimum
/// (`TooLittleSolReceived`). The names say SOL; the errors are the same
/// on a curve quoted in a token.
const TOO_FEW_TOKENS: u32 = 6_042;
const TOO_MUCH_TAKEN: u32 = 6_002;
const TOO_LITTLE_PAID: u32 = 6_003;

/// The program's own errors for a trade on a curve that sold its last
/// token (`BondingCurveComplete`), and for a buy of more tokens than the
/// curve has left (`NotEnoughTokensToBuy`).
const CURVE_COMPLETE: u32 = 6_005;
const NOT_ENOUGH_TOKENS: u32 = 6_021;
/// And for a sale its curve cannot pay out of what it holds of its quote,
/// where the program's arithmetic stops (6024).
const CANNOT_PAY: u32 = 6_024;
/// And for a pinned buy of no tokens, or an exact-in buy whose minimum is
/// zero (`BuyZeroAmount`), and a spend that does not cover its fees
/// (`BuyNotEnoughSolToCoverFees`, the same on a curve quoted in a token).
const BUY_ZERO_AMOUNT: u32 = 6_020;
const SPEND_UNDER_ITS_FEES: u32 = 6_041;
/// The error of the framework the program is written in for data it
/// cannot read as its instruction (`InstructionDidNotDeserialize`).
const UNREADABLE: u32 = 102;

/// The error the program refuses `req` with, one atom past its limit.
fn past_its_limit(pool: &dyn Pool, req: &LegReq) -> u32 {
    match (req.input == pool.pair().quote.mint, req.mode) {
        (true, Mode::ExactIn) => TOO_FEW_TOKENS,
        (true, Mode::ExactOut) => TOO_MUCH_TAKEN,
        (false, _) => TOO_LITTLE_PAID,
    }
}

/// **What every trade is held to** ([`proof::holds`]), **and what a
/// trade of this venue is held to besides**: its leg declares no less
/// than its instructions burnt, and each transfer it made burnt no more
/// than its mint's number. The number is the leg's own, by its
/// instruction, by the transfers of its two mints and by the tries of
/// the addresses the program derives for it, with nothing in it for what
/// a caller sends beside the trade and nothing missing from it.
fn holds(
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    req: &LegReq,
    ran: &Ran,
    amounts: (u64, u64),
) -> Result<(), String> {
    proof::holds(bench, case, pool, req, ran, amounts)?;
    let (declared, burnt) = (ran.leg.compute_units, ran.leg_units());
    if u64::from(declared) < burnt {
        return Err(format!(
            "the leg's instructions burnt {burnt} compute units, and it declares {declared}"
        ));
    }
    transfers_burn_what_their_mints_say(bench, case, pool, ran)
}

/// **Every transfer of a trade burnt what `dad-token` reads off its mint,
/// and the trade made no more transfers than its leg declares.**
///
/// A leg declares, beside the program's own units, one transfer of the
/// coin and, on a curve quoted in a token, two of the quote, four under
/// the second family and one less for a mayhem coin, each at what its
/// token program burns for the mint
/// ([`dad_token::compute::transfer_units`]). The calls the trade's
/// instruction made of the token programs are read from the runtime's
/// lines, and held to that: taken from the one that burnt the most down,
/// each burnt no more than the transfer the leg declares in its place.
/// And where the two mints are as the case recorded them, each burnt the
/// number of one of the two mints, to the unit.
fn transfers_burn_what_their_mints_say(
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    ran: &Ran,
) -> Result<(), String> {
    let pair = pool.pair();
    let read = |side: &Side| -> Result<(u64, bool), String> {
        let mint = bench
            .account(&side.mint)
            .ok_or_else(|| format!("{}: no mint", side.mint))?;
        let units = compute::transfer_units(&side.mint, &mint.data, &side.token_program)
            .map_err(|e| format!("{}: {e}", side.mint))?;
        let recorded = case
            .accounts
            .get(&side.mint)
            .is_some_and(|recorded| recorded.data == mint.data);
        Ok((u64::from(units), recorded))
    };
    let (base, base_recorded) = read(&pair.base)?;
    let mut declared = vec![base];
    let mut quote_recorded = true;
    let mut quote = 0;
    if !pair.quote.native {
        let second_family = [
            program::instruction::BUY_EXACT_QUOTE_IN_V2,
            program::instruction::BUY_V2,
            program::instruction::SELL_V2,
        ]
        .contains(&ran.leg.swap.data[..8].try_into().unwrap());
        let mayhem = state(bench, pool).is_mayhem_mode == Some(true);
        let transfers = (if second_family { 4 } else { 2 }) - usize::from(mayhem);
        (quote, quote_recorded) = read(&pair.quote)?;
        declared.extend(std::iter::repeat_n(quote, transfers));
    }
    declared.sort_unstable_by(|a, b| b.cmp(a));
    let calls = ran.outcome.token_calls();
    let mut burnt: Vec<u64> = calls.iter().map(|(_, units)| *units).collect();
    burnt.sort_unstable_by(|a, b| b.cmp(a));
    if burnt.is_empty() {
        return Err("the trade moved no token".into());
    }
    if burnt.len() > declared.len() || burnt.iter().zip(&declared).any(|(burnt, of)| burnt > of) {
        return Err(format!(
            "the trade's transfers burnt {burnt:?}, and the leg declares {declared:?} for them"
        ));
    }
    if base_recorded && quote_recorded {
        for (program, units) in &calls {
            let its_mints = (*program == pair.base.token_program && *units == base)
                || (*program == pair.quote.token_program && *units == quote);
            if !its_mints {
                return Err(format!(
                    "a transfer under {program} burnt {units}, and the mints' numbers are \
                     {base} and {quote}"
                ));
            }
        }
    }
    Ok(())
}

/// What a trader's first sale sells, in atoms of the coin: on the curves
/// quoted in SOL the first pays less than the rent of the account the
/// program keeps of a trader's volume, and the second more.
const FIRST_SALES: [u64; 2] = [1_000_000_000, 10_000_000_000_000];

/// What a buy spends, in atoms of the curve's quote: from a thousandth of
/// a cent to a thousand dollars or a SOL.
const SPENDS: [u64; 5] = [1_000, 1_000_000, 10_000_000, 100_000_000, 1_000_000_000];

/// The curve of a case and its mint: the account the module calls a pool,
/// and the mint whose curve it is.
fn curve_of(case: &Case) -> (Address, Address) {
    let info = MODULE.info();
    for (curve, account) in &case.accounts {
        if info.role(&account.owner, &account.data) != Some(Role::Pool) {
            continue;
        }
        for mint in case.accounts.keys() {
            if program::bonding_curve(mint) == Some(*curve) {
                return (*curve, *mint);
            }
        }
    }
    panic!("a case with no curve and its mint");
}

/// The case's curve, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let (curve, mint) = curve_of(case);
    let found = MODULE.derive(&mint);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].pool, curve);
    MODULE
        .open(&found[0], &bench.chain())
        .unwrap_or_else(|refusal| panic!("{curve}: {refusal}"))
}

fn state(bench: &Bench, pool: &dyn Pool) -> BondingCurve {
    BondingCurve::decode(&bench.account(&pool.key()).unwrap().data).unwrap()
}

/// **What the curve's account lacks for the forty bytes its next trade
/// grows it by**, where it is of the 166 bytes of every curve before the
/// creation-slot tax and holds the rent of those: the rent of the
/// difference, 203,200 lamports at 5,080 a byte; nothing on an account
/// of today's length.
fn grows_by(bench: &Bench, pool: &dyn Pool) -> u64 {
    let len = bench.account(&pool.key()).unwrap().data.len();
    let rent = |len| bench.svm.minimum_balance_for_rent_exemption(len);
    rent(BondingCurve::LEN.max(len)) - rent(len)
}

/// The cases whose curve trades.
fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(_, case, bench)| !state(bench, &*open(bench, case)).complete)
        .collect()
}

/// What a buy of `spend` leaves with the trader, as the module says: the
/// atom its fees round away, or nothing.
fn left_of(bench: &Bench, pool: &dyn Pool, spend: u64) -> u64 {
    let kept = pool.keeps_input(&Query {
        accounts: &bench.chain(),
        clock: &bench.clock(),
        input: pool.pair().quote.mint,
        amount: spend,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    });
    u64::from(kept == Kept::Dust)
}

/// A buy of `spend` of the curve's quote, at zero slippage, held to the
/// quote and to what every swap is held to. What the trader received.
fn buy(name: &str, case: &Case, bench: &mut Bench, spend: u64) -> (LegReq, Ran) {
    let pool = open(bench, case);
    let pair = pool.pair();
    let what = format!("{name}: a buy of {spend}");
    let quoted = quote(
        bench,
        &*pool,
        &pair.quote.mint,
        spend,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let req = request(
        bench,
        &*pool,
        &pair.quote.mint,
        spend,
        quoted.amount,
        Mode::ExactIn,
    );
    // One atom more than the quote is not paid: the minimum the leg
    // wrote is the request's.
    one_atom_short(bench, &*pool, &req, TOO_FEW_TOKENS)
        .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
    let reserve = state(bench, &*pool).real_quote_reserves;
    let takes = spend - left_of(bench, &*pool, spend);
    let ran = swap(bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, &*pool, &req, &ran, (takes, quoted.amount))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    // The fee the quote states is what the trader spent less what the
    // curve's reserve got.
    assert_eq!(quoted.fee_mint, pair.quote.mint, "{what}");
    assert_eq!(
        i128::from(quoted.fee_amount),
        i128::from(takes)
            - (i128::from(state(bench, &*pool).real_quote_reserves) - i128::from(reserve)),
        "{what}: the fee the quote states"
    );
    assert_eq!(
        ran.outcome.token_delta(&ran.leg.destination),
        i128::from(quoted.amount),
        "{what}: the tokens received against the quote"
    );
    if pair.quote.native {
        // The bench holds every account that decides the rent: what the
        // leg declared is what the venue took, to the lamport.
        assert_eq!(
            lamports_beyond(bench, &*pool, &req, &ran, (takes, quoted.amount)),
            i128::from(ran.leg.payer_rent),
            "{what}: the rent the venue took against what the leg declared"
        );
    } else {
        assert_eq!(
            -ran.outcome.token_delta(&ran.leg.source),
            i128::from(takes),
            "{what}: the quote tokens the trader paid"
        );
    }
    (req, ran)
}

/// A sale of `tokens` the trader holds, at zero slippage, held to the
/// quote and to what every swap is held to: refused asked one atom more,
/// paid the quote to the atom, and the fee the quote states is what left
/// the curve's reserve and did not reach the trader. In SOL the trader's
/// lamports also pay the rent the leg declares. Sent beside the creation
/// of its token accounts, as every swap is. The quote, and what ran.
fn sell(name: &str, case: &Case, bench: &mut Bench, tokens: u64) -> (dad_venue::Quoted, Ran) {
    let pool = open(bench, case);
    let pair = pool.pair();
    let what = format!("{name}: a sale of {tokens}");
    let quoted = quote(
        bench,
        &*pool,
        &pair.base.mint,
        tokens,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let req = request(
        bench,
        &*pool,
        &pair.base.mint,
        tokens,
        quoted.amount,
        Mode::ExactIn,
    );
    one_atom_short(bench, &*pool, &req, TOO_LITTLE_PAID)
        .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
    let reserve = state(bench, &*pool).real_quote_reserves;
    let ran = swap(bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, &*pool, &req, &ran, (tokens, quoted.amount))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(
        i128::from(quoted.fee_amount),
        i128::from(reserve)
            - i128::from(state(bench, &*pool).real_quote_reserves)
            - i128::from(quoted.amount),
        "{what}: the fee the quote states"
    );
    // In SOL the trader also pays, out of the same lamports, the rent the
    // leg declares, to the lamport where the bench holds every account
    // that decides it.
    let received = if pair.quote.native {
        ran.outcome.lamport_delta(&bench.trader)
            + i128::from(ran.outcome.fee)
            + i128::from(ran.leg.payer_rent)
    } else {
        ran.outcome.token_delta(&ran.leg.destination)
    };
    assert_eq!(received, i128::from(quoted.amount), "{what}: received");
    (quoted, ran)
}

/// **What the program charged a trade of the first family**, as the
/// accounts show it: what the curve's account counts of the creator's and
/// the protocol's fees, which stay on the curve until they are swept, from
/// `before` to `after`; and what the buyback recipient the trade names,
/// its fourteenth account, received of the quote, the share of the
/// protocol's fee paid out at once.
fn charged(before: &BondingCurve, after: &BondingCurve, ran: &Ran, native: bool) -> i128 {
    assert!(
        [
            program::instruction::BUY_EXACT_QUOTE_IN_V3,
            program::instruction::BUY_V3,
            program::instruction::SELL_V3,
        ]
        .contains(&ran.leg.swap.data[..8].try_into().unwrap()),
        "a trade of the first family"
    );
    let kept = |curve: &BondingCurve| {
        i128::from(curve.creator_fee.unwrap()) + i128::from(curve.protocol_fees.unwrap())
    };
    let buyback = ran.leg.swap.accounts[13].pubkey;
    let paid_out = if native {
        ran.outcome.lamport_delta(&buyback)
    } else {
        ran.outcome.token_delta(&buyback)
    };
    kept(after) - kept(before) + paid_out
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets and in each mode the venue has, was recorded or
/// was asked for at the slot and found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut legs, mut named, mut no_pinned_sale) = (0, 0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    // A leg is built on a curve that is complete too:
                    // what it names was asked for all the same.
                    let req = request(&bench, &*pool, &input, 1_000_000, 1, mode);
                    let leg = match pool.leg(&req, &bench.chain(), &bench.clock()) {
                        Ok(leg) => leg,
                        // No instruction pins the output of a sale.
                        Err(Decline::ExactOutShape(_)) => {
                            assert_eq!((input, mode), (pair.base.mint, Mode::ExactOut));
                            no_pinned_sale += 1;
                            continue;
                        }
                        Err(decline) => panic!("{what}: wallet {who}, {mode:?}: {decline}"),
                    };
                    let keys = names(&leg);
                    legs += 1;
                    named += keys.len();
                    assert_eq!(
                        unaccounted(&case, &fresh, keys),
                        [],
                        "{what}: wallet {who}, {mode:?}: named"
                    );
                }
            }
        }
    }
    assert_eq!(
        (read, legs, named, no_pinned_sale),
        (94, 288, 8_872, 96),
        "accounts read, legs, accounts named, sales no leg pins"
    );
}

/// **A buy pays what the module quoted, to the atom**, on every curve
/// that trades, and takes the spend, the fee and the rent the leg
/// declared, and not a lamport more.
#[test]
fn a_buy_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut over, mut furthest) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        for spend in SPENDS {
            let mut bench = fresh.clone();
            let (req, ran) = buy(&name, &case, &mut bench, spend);
            // The trader's first trade: the leg creates the account the
            // program keeps of its volume, first and at the top level.
            assert_eq!(
                ran.leg.before.len(),
                1,
                "{name}: the accumulator is created first"
            );
            let pool = open(&fresh, &case);
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &fresh.chain(),
                &fresh.clock(),
            )
            .unwrap_or_else(|why| panic!("{name}: a buy of {spend}: {why}"));
            if ran.over_declared_permille() > 0 {
                over += 1;
                furthest = furthest.max(ran.over_declared_permille());
            }
            println!(
                "{name}: a buy of {spend}: {} tokens, rent {}, leg declared {} and burnt {}",
                ran.outcome.token_delta(&ran.leg.destination),
                ran.leg.payer_rent,
                ran.leg.compute_units,
                ran.leg_units()
            );
            ran_all += 1;
        }
    }
    println!(
        "{ran_all} buys ran; {over} burnt more than the leg declared, the furthest by {furthest}‰"
    );
    // The cases' own numbers: a case recorded again changes them, and so
    // does a module that answers otherwise.
    assert_eq!((ran_all, over), (55, 0), "ran, over");
}

/// **A buy whose net and fees come to an atom less than its spend is
/// quoted, and the program fills it**: the leg names the whole spend, the
/// trader receives the quote and keeps the atom ([`buy`] holds each to
/// that), and the buy of an atom less is the same buy. On every curve that
/// trades, the first such spends past each of four sizes; and past the
/// curve's last token, where its second part leaves the atom.
#[test]
fn a_buy_leaves_the_atom_its_fees_round_away() {
    let (mut on_the_curve, mut past_it) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let input = pool.pair().quote.mint;
        let priced = |spend| quote(&fresh, &*pool, &input, spend, Mode::ExactIn, Walk::WIDEST);
        let next = |from: u64| {
            (from..from + 50_000)
                .find(|spend| priced(*spend).is_ok() && left_of(&fresh, &*pool, *spend) == 1)
                .unwrap_or_else(|| panic!("{name}: no spend past {from} leaves an atom"))
        };
        for from in [1_000_003, 10_000_019, 50_001_301, 1_000_000_007] {
            let spend = next(from);
            assert_eq!(priced(spend), priced(spend - 1), "{name}: {spend}");
            buy(&name, &case, &mut fresh.clone(), spend);
            on_the_curve += 1;
        }
        let left = state(&fresh, &*pool).real_token_reserves;
        let Some(from) = (9..=14)
            .map(|exponent| 2 * 10u64.pow(exponent))
            .find(|spend| priced(*spend).is_ok_and(|quoted| quoted.amount > left))
        else {
            continue;
        };
        let spend = next(from);
        let what = format!("{name}: a buy of {spend} past the curve");
        let quoted = priced(spend).unwrap();
        assert_eq!(Ok(quoted), priced(spend - 1), "{what}");
        let mut bench = fresh.clone();
        let req = request(&bench, &*pool, &input, spend, quoted.amount, Mode::ExactIn);
        one_atom_short(&bench, &*pool, &req, TOO_FEW_TOKENS)
            .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
        let amounts = (spend - 1, quoted.amount);
        holds(&bench, &case, &*pool, &req, &ran, amounts)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(quoted.amount),
            "{what}: the tokens received against the quote"
        );
        if pool.pair().quote.native {
            assert_eq!(
                lamports_beyond(&bench, &*pool, &req, &ran, amounts),
                i128::from(ran.leg.payer_rent),
                "{what}: the atom stays with the trader"
            );
        } else {
            assert_eq!(
                -ran.outcome.token_delta(&ran.leg.source),
                i128::from(spend - 1),
                "{what}: the atom stays with the trader"
            );
        }
        past_it += 1;
    }
    println!("{on_the_curve} on a curve, {past_it} past its last token");
    assert_eq!((on_the_curve, past_it), (44, 7), "on a curve, past it");
}

/// **A sale pays what the module quoted, to the atom.** A buy first: the
/// trader holds the coin, and every account a trade creates for it exists,
/// so that the sale takes no rent at all.
#[test]
fn a_sale_pays_what_the_module_quoted_to_the_atom() {
    let mut ran_all = 0;
    for (name, case, fresh) in trading() {
        let mut bench = fresh.clone();
        let (_, bought) = buy(&name, &case, &mut bench, 50_000_000);
        let held = bought.outcome.token_delta(&bought.leg.destination) as u64;
        for part in [held / 7, held / 3, held - held / 7 - held / 3] {
            // The curve moved: it is opened again from the chain.
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let what = format!("{name}: a sale of {part}");
            let quoted = quote(
                &bench,
                &*pool,
                &pair.base.mint,
                part,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let req = request(
                &bench,
                &*pool,
                &pair.base.mint,
                part,
                quoted.amount,
                Mode::ExactIn,
            );
            one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let before = bench.clone();
            let reserve = state(&bench, &*pool).real_quote_reserves;
            let leg = pool
                .leg(&req, &bench.chain(), &bench.clock())
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            let creations = creations(&bench, &leg);
            let outcome = bench
                .run(&leg)
                .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
            let ran = Ran {
                leg,
                outcome,
                creations,
            };
            assert_eq!(ran.created(), 0, "{what}: every account is there");
            holds(&bench, &case, &*pool, &req, &ran, (part, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(ran.leg.payer_rent, 0, "{what}: nothing is left to create");
            // The fee the quote states is what left the curve's reserve
            // and did not reach the trader.
            assert_eq!(
                i128::from(quoted.fee_amount),
                i128::from(reserve)
                    - i128::from(state(&bench, &*pool).real_quote_reserves)
                    - i128::from(quoted.amount),
                "{what}: the fee the quote states"
            );
            assert!(ran.leg.before.is_empty(), "{what}");
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.source),
                -i128::from(part),
                "{what}: the tokens the trader gave"
            );
            if pair.quote.native {
                assert_eq!(
                    ran.outcome.lamport_delta(&bench.trader),
                    i128::from(quoted.amount) - i128::from(ran.outcome.fee),
                    "{what}: the lamports the trader received"
                );
                // Said to pay one lamport less, the sale left the trader
                // a lamport nobody accounts for: the check sees a lamport.
                let amounts = (part, quoted.amount - 1);
                let refused = holds(&bench, &case, &*pool, &req, &ran, amounts);
                assert!(
                    refused.is_err_and(|why| why.starts_with("-1 lamports left the payer")),
                    "{what}"
                );
            } else {
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(quoted.amount),
                    "{what}: the quote tokens the trader received"
                );
            }
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &before.chain(),
                &before.clock(),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 33, "sales");
}

/// **A buy that pins the tokens wanted**: the program delivers exactly
/// them and takes exactly what the module quoted.
#[test]
fn a_pinned_buy_takes_what_the_module_quoted_to_the_atom() {
    let mut ran_all = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for spend in [1_000_000u64, 100_000_000] {
            let what = format!("{name}: the tokens of about {spend}, pinned");
            let reference = quote(
                &fresh,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let want = reference.amount / 2;
            let quoted = quote(
                &fresh,
                &*pool,
                &pair.quote.mint,
                want,
                Mode::ExactOut,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let mut bench = fresh.clone();
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                quoted.amount,
                want,
                Mode::ExactOut,
            );
            // Allowed one atom less than it takes, it is refused: the
            // maximum the leg wrote is the request's.
            one_atom_short(&bench, &*pool, &req, TOO_MUCH_TAKEN)
                .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
            let reserve = state(&bench, &*pool).real_quote_reserves;
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {want} for {}: {why}", quoted.amount));
            holds(&bench, &case, &*pool, &req, &ran, (quoted.amount, want))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            // The fee the quote states is what was taken less what the
            // curve's reserve got.
            assert_eq!(
                (quoted.fee_mint, i128::from(quoted.fee_amount)),
                (
                    pair.quote.mint,
                    i128::from(quoted.amount)
                        - (i128::from(state(&bench, &*pool).real_quote_reserves)
                            - i128::from(reserve))
                ),
                "{what}: the fee the quote states"
            );
            assert_eq!(
                ran.leg.amount_in_at, None,
                "{what}: a pinned output goes verbatim"
            );
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(want),
                "{what}: the tokens pinned"
            );
            if pair.quote.native {
                assert_eq!(
                    lamports_beyond(&bench, &*pool, &req, &ran, (quoted.amount, want)),
                    i128::from(ran.leg.payer_rent),
                    "{what}: the lamports the trader paid against the quote"
                );
            } else {
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.source),
                    -i128::from(quoted.amount),
                    "{what}: the quote tokens the trader paid"
                );
            }
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 22, "pinned buys");
}

/// **A curve that is complete trades no more**: the module says so, and
/// the program refuses the buy and the sale built all the same.
#[test]
fn a_complete_curve_is_refused_by_both() {
    let mut both = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        if !state(&fresh, &*pool).complete {
            continue;
        }
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input} into a complete curve");
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                match quote(&fresh, &*pool, &input, 1_000_000, mode, Walk::WIDEST) {
                    Err(Refusal::Inactive(_)) => {}
                    // No instruction pins the output of a sale: said
                    // before the curve's state is.
                    Err(Refusal::Unsupported(_)) if input == pair.base.mint => {}
                    other => panic!("{what}: {other:?}"),
                }
            }
            let mut bench = fresh.clone();
            if input == pair.base.mint {
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &pair.base.token_program, 1_000_000)
                    .unwrap();
            }
            let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
            let sent = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            let why = sent
                .outcome
                .err()
                .unwrap_or_else(|| panic!("{what}: the program traded"));
            assert!(
                is_the_venues(&why, &program::PROGRAM, CURVE_COMPLETE),
                "{what}: {why}"
            );
            println!("{what}: refused by both ({why})");
            both += 1;
        }
    }
    assert_eq!(both, 2, "refused by both");
}

/// **The buy that empties a curve.** A buy larger than what the curve has
/// left sells its last tokens, completes it, and buys the rest at the
/// price of the pool the migration opens: the module quotes both parts
/// and the program fills them, to the atom. Where the program has no
/// second part (a mayhem coin, a coin that pays cashback) the module
/// answers that the curve cannot fill the amount, and the program refuses
/// the same buy.
#[test]
fn the_buy_that_empties_a_curve_is_quoted_where_the_program_fills_it() {
    let (mut filled, mut refused) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let left = state(&fresh, &*pool).real_token_reserves;
        // The first spend, by powers of ten, that buys more than the
        // curve has left, or that the module refuses.
        let mut settled = false;
        for exponent in 9..=14 {
            let spend = 2 * 10u64.pow(exponent);
            let what = format!("{name}: a buy of {spend} past the curve's last {left} tokens");
            let mut bench = fresh.clone();
            match quote(
                &fresh,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            ) {
                Ok(quoted) if quoted.amount <= left => continue,
                Ok(quoted) => {
                    let req = request(
                        &bench,
                        &*pool,
                        &pair.quote.mint,
                        spend,
                        quoted.amount,
                        Mode::ExactIn,
                    );
                    one_atom_short(&bench, &*pool, &req, TOO_FEW_TOKENS)
                        .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
                    let ran = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                        .ran()
                        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
                    holds(&bench, &case, &*pool, &req, &ran, (spend, quoted.amount))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.destination),
                        i128::from(quoted.amount),
                        "{what}: the tokens received against the quote"
                    );
                    assert!(
                        state(&bench, &*pool).complete,
                        "{what}: the curve is complete"
                    );
                    // The fee the quote states, both parts of it, is what
                    // the program charged.
                    let was = state(&fresh, &*pool);
                    let native = pair.quote.native;
                    assert_eq!(
                        charged(&was, &state(&bench, &*pool), &ran, native),
                        i128::from(quoted.fee_amount),
                        "{what}: the fee the quote states, against what the program charged"
                    );
                    // The curve's part: the fee of a pinned buy of the
                    // curve's last tokens on the same curve, which the
                    // program charges as quoted too. The rest is the part
                    // of the pool after the curve.
                    let last = quote(
                        &fresh,
                        &*pool,
                        &pair.quote.mint,
                        left,
                        Mode::ExactOut,
                        Walk::WIDEST,
                    )
                    .unwrap_or_else(|refusal| panic!("{what}: its last tokens: {refusal}"));
                    let mut alone = fresh.clone();
                    let req = request(
                        &alone,
                        &*pool,
                        &pair.quote.mint,
                        last.amount,
                        left,
                        Mode::ExactOut,
                    );
                    let ran_last = swap(&mut alone, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                        .ran()
                        .unwrap_or_else(|why| panic!("{what}: its last tokens: {why}"));
                    holds(&alone, &case, &*pool, &req, &ran_last, (last.amount, left))
                        .unwrap_or_else(|why| panic!("{what}: its last tokens: {why}"));
                    assert!(
                        state(&alone, &*pool).complete,
                        "{what}: its last tokens complete the curve"
                    );
                    assert_eq!(
                        charged(&was, &state(&alone, &*pool), &ran_last, native),
                        i128::from(last.fee_amount),
                        "{what}: the fee of the curve's part, against what the program charged"
                    );
                    assert!(
                        quoted.fee_amount > last.fee_amount,
                        "{what}: the pool's part of the fee"
                    );
                    println!(
                        "{what}: {} tokens, leg declared {} and burnt {}; fee {}, of it the \
                         curve's {} and the pool's {}",
                        quoted.amount,
                        ran.leg.compute_units,
                        ran.leg_units(),
                        quoted.fee_amount,
                        last.fee_amount,
                        quoted.fee_amount - last.fee_amount
                    );
                    filled += 1;
                }
                Err(Refusal::NoDepth) => {
                    // The same buy, built for one atom out: the program
                    // refuses it too.
                    let req = request(&bench, &*pool, &pair.quote.mint, spend, 1, Mode::ExactIn);
                    let sent = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let why = sent
                        .outcome
                        .err()
                        .unwrap_or_else(|| panic!("{what}: the program filled it"));
                    assert!(
                        is_the_venues(&why, &program::PROGRAM, NOT_ENOUGH_TOKENS),
                        "{what}: {why}"
                    );
                    println!("{what}: refused by both ({why})");
                    refused += 1;
                }
                Err(other) => panic!("{what}: {other}"),
            }
            settled = true;
            break;
        }
        assert!(settled, "{name}: no spend reached the end of the curve");
    }
    assert_eq!((filled, refused), (7, 4), "filled, refused by both");
}

/// **A buy for another wallet pays that wallet**, and a sale pays only
/// the wallet that signs: the module builds no sale for another wallet,
/// and the program refuses one whose quote account was swapped for
/// another wallet's.
#[test]
fn a_buy_pays_another_wallet_and_a_sale_only_its_signer() {
    let (mut bought, mut declined, mut refused) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let info = MODULE.info();
        assert!(
            info.pays_another_wallet(&pair, &pair.quote.mint),
            "{name}: a buy"
        );
        assert!(
            !info.pays_another_wallet(&pair, &pair.base.mint),
            "{name}: a sale"
        );

        // The buy, with an account of the coin of the trader's own that
        // must not be the one paid.
        let what = format!("{name}: a buy for another wallet");
        let spend = 10_000_000;
        let mut bench = fresh.clone();
        let trader = bench.trader;
        let own = bench
            .fund(&trader, &pair.base.mint, &pair.base.token_program, 77)
            .unwrap();
        let quoted = quote(
            &bench,
            &*pool,
            &pair.quote.mint,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let mut req = request(
            &bench,
            &*pool,
            &pair.quote.mint,
            spend,
            quoted.amount,
            Mode::ExactIn,
        );
        req.recipient = ANOTHER;
        one_atom_short(&bench, &*pool, &req, TOO_FEW_TOKENS)
            .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        holds(&bench, &case, &*pool, &req, &ran, (spend, quoted.amount))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        // The other wallet's token account is one the case accounts for,
        // as every address the leg names.
        assert_eq!(
            unaccounted(&case, &fresh, names(&ran.leg)),
            [],
            "{what}: named"
        );
        let paid = ran.outcome.tokens[&ran.leg.destination]
            .1
            .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
        assert_eq!(paid.owner, ANOTHER, "{what}: whose account was paid");
        assert_eq!(paid.amount, quoted.amount, "{what}: what it was paid");
        assert_ne!(ran.leg.destination, own, "{what}");
        assert_eq!(
            bench
                .account(&own)
                .map(|account| account.data[64..72].to_vec()),
            Some(77u64.to_le_bytes().to_vec()),
            "{what}: the trader's own account of the coin"
        );
        bought += 1;

        // The sale: the trader holds the coin now.
        let what = format!("{name}: a sale for another wallet");
        let trader = bench.trader;
        bench
            .fund(
                &trader,
                &pair.base.mint,
                &pair.base.token_program,
                1_000_000_000,
            )
            .unwrap();
        let pool = open(&bench, &case);
        let quoted = quote(
            &bench,
            &*pool,
            &pair.base.mint,
            1_000_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let mut req = request(
            &bench,
            &*pool,
            &pair.base.mint,
            1_000_000_000,
            quoted.amount,
            Mode::ExactIn,
        );
        req.recipient = ANOTHER;
        match pool.leg(&req, &bench.chain(), &bench.clock()) {
            Err(Decline::Recipient(_)) => declined += 1,
            other => panic!("{what}: {other:?}"),
        }
        // On a curve quoted in SOL a sale names no account for what it
        // pays: the signer's own lamports. On one quoted in a token it
        // names the signer's token account, and the program checks it.
        if pair.quote.native {
            continue;
        }
        req.recipient = bench.trader;
        let leg = pool
            .leg(&req, &bench.chain(), &bench.clock())
            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
        let theirs = bench
            .fund(&ANOTHER, &pair.quote.mint, &pair.quote.token_program, 0)
            .unwrap();
        let mut redirected = leg.clone();
        let mut swapped = 0;
        for meta in &mut redirected.swap.accounts {
            if meta.pubkey == leg.destination {
                meta.pubkey = theirs;
                swapped += 1;
            }
        }
        assert_eq!(
            swapped, 1,
            "{what}: the sale names the trader's quote account once"
        );
        let why = bench
            .clone()
            .run(&redirected)
            .err()
            .unwrap_or_else(|| panic!("{what}: the program paid another wallet"));
        assert!(
            is_an_error_of(&why, &program::PROGRAM),
            "{what}: not the venue's own refusal: {why}"
        );
        println!("{what}: refused by the program ({why})");
        // The same sale, as the module built it, runs, and pays the
        // signer what the module quoted; asked one atom more it does not.
        one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
            .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
        let creations = creations(&bench, &leg);
        let outcome = bench
            .run(&leg)
            .unwrap_or_else(|why| panic!("{what}: the sale itself: {why}"));
        let ran = Ran {
            leg,
            outcome,
            creations,
        };
        holds(
            &bench,
            &case,
            &*pool,
            &req,
            &ran,
            (1_000_000_000, quoted.amount),
        )
        .unwrap_or_else(|why| panic!("{what}: the sale itself: {why}"));
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(quoted.amount),
            "{what}: the sale itself"
        );
        refused += 1;
    }
    assert_eq!(
        (bought, declined, refused),
        (11, 11, 4),
        "bought, declined, refused"
    );
}

/// **The account the program keeps of a trader's volume.** Its length is
/// the one the module budgets its rent on; a sale that is the trader's
/// first trade has the leg create the account first, at the payer's cost;
/// where somebody sent lamports to its address, the creation takes only
/// what the rent still lacks. The sale's minimum is the request's all the
/// same, whether it pays less than that rent or more: asked one atom
/// more than it pays, each of these sales is refused.
#[test]
fn the_volume_accumulator_costs_what_the_leg_declares() {
    let (mut ran_all, mut cannot_pay) = (0, 0);
    // On a curve quoted in SOL: the sales that pay less than the
    // accumulator's rent, and the ones that pay more.
    let (mut under_the_rent, mut over_the_rent) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let accumulator = program::user_volume_accumulator(&fresh.trader).unwrap();
        assert!(fresh.account(&accumulator).is_none(), "{name}");
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        for (funded, tokens) in [0u64, 1, 500_000, rent, rent + 9]
            .into_iter()
            .flat_map(|funded| FIRST_SALES.map(|tokens| (funded, tokens)))
        {
            let what =
                format!("{name}: a first sale of {tokens}, {funded} lamports at the accumulator");
            let mut bench = fresh.clone();
            if funded > 0 {
                bench
                    .svm
                    .set_account(
                        accumulator,
                        solana_account::Account {
                            lamports: funded,
                            ..Default::default()
                        },
                    )
                    .unwrap();
            }
            let quoted = match quote(
                &bench,
                &*pool,
                &pair.base.mint,
                tokens,
                Mode::ExactIn,
                Walk::WIDEST,
            ) {
                Ok(quoted) => quoted,
                // A curve that holds less of its quote than the sale
                // is worth: the program does not pay it either.
                Err(Refusal::NoDepth) => {
                    let req = request(&bench, &*pool, &pair.base.mint, tokens, 1, Mode::ExactIn);
                    let sent = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let why = sent
                        .outcome
                        .err()
                        .unwrap_or_else(|| panic!("{what}: the program paid"));
                    assert!(
                        is_the_venues(&why, &program::PROGRAM, CANNOT_PAY),
                        "{what}: not the venue's own refusal: {why}"
                    );
                    println!("{what}: a curve that cannot pay, refused by both ({why})");
                    cannot_pay += 1;
                    continue;
                }
                Err(other) => panic!("{what}: {other}"),
            };
            let req = request(
                &bench,
                &*pool,
                &pair.base.mint,
                tokens,
                quoted.amount,
                Mode::ExactIn,
            );
            // One atom more than the quote is not paid: the minimum of a
            // first sale is the request's, whatever the creation costs.
            let trader = bench.trader;
            bench
                .fund(&trader, &pair.base.mint, &pair.base.token_program, tokens)
                .unwrap();
            one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
            holds(&bench, &case, &*pool, &req, &ran, (tokens, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(ran.leg.before.len(), 1, "{what}: created first");
            assert_eq!(
                ran.leg.swap.data[16..24],
                quoted.amount.to_le_bytes(),
                "{what}: the minimum in the instruction"
            );
            assert_eq!(
                ran.leg.payer_rent,
                rent.saturating_sub(funded) + grows_by(&fresh, &*pool),
                "{what}: what the leg declares"
            );
            assert_eq!(
                lamports_beyond(&bench, &*pool, &req, &ran, (tokens, quoted.amount)),
                i128::from(ran.leg.payer_rent),
                "{what}: what the creation took"
            );
            if pair.quote.native {
                under_the_rent += usize::from(quoted.amount < rent);
                over_the_rent += usize::from(quoted.amount > rent);
            } else {
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(quoted.amount),
                    "{what}: the quote tokens the sale pays"
                );
            }
            let made = bench.account(&accumulator).unwrap();
            assert_eq!(made.owner, program::PROGRAM, "{what}");
            assert_eq!(made.data.len(), ACCUMULATOR_LEN, "{what}: its length");
            ran_all += 1;
        }
    }
    println!(
        "{ran_all} first sales ran, {cannot_pay} on a curve that cannot pay; on a curve quoted \
         in SOL {under_the_rent} paid less than the accumulator's rent and {over_the_rent} more"
    );
    assert_eq!(
        (ran_all, cannot_pay, under_the_rent, over_the_rent),
        (55, 55, 25, 15),
        "first sales, on a curve that cannot pay, paying less than the accumulator's rent in \
         SOL, paying more"
    );
}

/// **Every wallet names a buyback recipient the program takes.** A trade
/// names one wallet of the program's list, picked from the payer's own
/// bytes: each of the bench's wallets buys, the leg names the wallet the
/// list has for it, the program takes it, and between them the wallets
/// meet the whole list.
#[test]
fn every_wallet_names_a_buyback_recipient_the_program_takes() {
    let mut ran_all = 0;
    for (name, case, fresh) in trading() {
        let global = Global::decode(&fresh.account(&program::GLOBAL).unwrap().data).unwrap();
        let list = &global.buyback_fee_recipients;
        assert_eq!(list.len(), usize::from(WALLETS), "{name}: the list");
        let mut met = std::collections::BTreeSet::new();
        for n in 0..WALLETS {
            let mut bench = fresh.as_wallet(n);
            assert_eq!((bench.trader, bench.payer), (wallet(n), wallet(n)));
            let recipient = global.buyback_recipient(&wallet(n)).unwrap();
            let (_, ran) = buy(
                &format!("{name}, wallet {n}"),
                &case,
                &mut bench,
                10_000_000,
            );
            // The wallet itself on a curve quoted in SOL, its token
            // account of the quote on one quoted in a token.
            let pair = open(&fresh, &case).pair();
            let named = if pair.quote.native {
                recipient
            } else {
                dad_token::pda::ata(&recipient, &pair.quote.token_program, &pair.quote.mint)
                    .unwrap()
            };
            assert!(
                ran.leg
                    .swap
                    .accounts
                    .iter()
                    .any(|meta| meta.pubkey == named),
                "{name}: wallet {n} names {recipient}"
            );
            met.insert(recipient);
            ran_all += 1;
        }
        assert_eq!(
            met.len(),
            list.len(),
            "{name}: the wallets meet the whole list"
        );
    }
    assert_eq!(ran_all, 88, "buys");
}

/// **Another wallet pays**: the fee, the token account and the account
/// the venue keeps of the trader's volume are the payer's, the swap's
/// amounts the trader's, and the two of them are the only signers.
#[test]
fn a_trade_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in trading() {
        let mut bench = fresh.clone();
        bench.payer = wallet(3);
        let rent = bench
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        let (req, bought) = buy(&name, &case, &mut bench, 50_000_000);
        assert_ne!(req.payer, req.trader);
        assert_eq!(
            bought.outcome.signers,
            [bench.payer, bench.trader],
            "{name}"
        );
        assert_eq!(
            bought.leg.payer_rent,
            rent + grows_by(&fresh, &*open(&fresh, &case)),
            "{name}: the payer creates the accumulator, and sends what the curve lacks"
        );
        // The sale back: nothing is left to create, and the payer pays
        // the fee alone.
        let pool = open(&bench, &case);
        let pair = pool.pair();
        let held = bought.outcome.token_delta(&bought.leg.destination) as u64;
        let what = format!("{name}: a sale of {held}, another wallet paying");
        let quoted = quote(
            &bench,
            &*pool,
            &pair.base.mint,
            held,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let req = request(
            &bench,
            &*pool,
            &pair.base.mint,
            held,
            quoted.amount,
            Mode::ExactIn,
        );
        one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
            .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        holds(&bench, &case, &*pool, &req, &ran, (held, quoted.amount))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(ran.outcome.signers, [bench.payer, bench.trader], "{what}");
        assert_eq!(
            ran.outcome.lamport_delta(&bench.payer),
            -i128::from(ran.outcome.fee),
            "{what}: the payer"
        );
        if pair.quote.native {
            assert_eq!(
                ran.outcome.lamport_delta(&bench.trader),
                i128::from(quoted.amount),
                "{what}: the trader"
            );
        }
        ran_all += 1;
    }
    assert_eq!(ran_all, 11, "buys and their sales");
}

/// What a caller holds of the trader's volume accumulator when it builds
/// a leg another wallet pays for.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Accumulator {
    /// Its address, and nothing is there.
    KnownAbsent,
    /// Nothing, and nothing is there.
    NotHeldAndAbsent,
    /// Nothing, and the account exists.
    NotHeldAndThere,
}

/// `pool`'s leg for `req`, on what the caller holds of the trader's
/// accumulator: the bench's chain, or the chain without that account.
fn leg_for(
    bench: &Bench,
    pool: &dyn Pool,
    req: &LegReq,
    knows: Accumulator,
) -> Result<Leg, Decline> {
    if knows == Accumulator::KnownAbsent {
        pool.leg(req, &bench.chain(), &bench.clock())
    } else {
        let accumulator = program::user_volume_accumulator(&req.trader).unwrap();
        pool.leg(req, &Without(bench.chain(), accumulator), &bench.clock())
    }
}

/// What a leg's own instructions send `to` by a transfer of the System
/// program.
fn sent_to(leg: &Leg, to: &Address) -> u64 {
    leg.before
        .iter()
        .filter(|ix| ix.program_id == SYSTEM_PROGRAM && ix.accounts[1].pubkey == *to)
        .map(|ix| u64::from_le_bytes(ix.data[4..12].try_into().unwrap()))
        .sum()
}

/// **The same trade, the trader paying for itself**, on the state `bench`
/// is in and on what the caller holds there: asked one atom more first,
/// then run at its quote and held as every swap is. What the program took
/// from the trader for the curve's rent, which is what it took beyond the
/// swap's amounts less the rent of the accumulator where the trade
/// created it; and the lamports of the curve's account after the trade.
/// The bench is left as it was.
fn the_traders_own(
    what: &str,
    case: &Case,
    bench: &Bench,
    pool: &dyn Pool,
    knows: Accumulator,
    input: &Address,
    (amount, quoted): (u64, u64),
) -> (i128, u64) {
    let what = format!("{what}; the same trade, the trader paying for itself");
    let mut own = bench.clone();
    own.payer = own.trader;
    let accumulator = program::user_volume_accumulator(&own.trader).unwrap();
    let is_there = |bench: &Bench| {
        bench
            .account(&accumulator)
            .is_some_and(|a| a.owner == program::PROGRAM)
    };
    let was_there = is_there(&own);
    let req = request(&own, pool, input, amount, quoted, Mode::ExactIn);
    let short = leg_for(&own, pool, &short_by_an_atom(&req), knows)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
    venue_refuses(&own, pool, &req, &short, past_its_limit(pool, &req))
        .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
    let leg =
        leg_for(&own, pool, &req, knows).unwrap_or_else(|decline| panic!("{what}: {decline}"));
    let creations = creations(&own, &leg);
    let outcome = own
        .run(&leg)
        .unwrap_or_else(|why| panic!("{what}: quoted {quoted}: {why}"));
    let ran = Ran {
        leg,
        outcome,
        creations,
    };
    holds(&own, case, pool, &req, &ran, (amount, quoted))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert!(is_there(&own), "{what}: the accumulator after the trade");
    let accumulators_rent = if was_there {
        0
    } else {
        own.svm.minimum_balance_for_rent_exemption(ACCUMULATOR_LEN)
    };
    (
        lamports_beyond(&own, pool, &req, &ran, (amount, quoted)) - i128::from(accumulators_rent),
        own.account(&pool.key()).unwrap().lamports,
    )
}

/// What a trade another wallet paid for came to.
struct Paid {
    /// What the payer sent the curve ahead of the trade.
    sent: u64,
    /// The accumulator was there before the trade.
    was_there: bool,
    /// The trade is of the second family of instructions.
    second_family: bool,
}

/// **A trade another wallet pays for**, the bench's payer paying, on the
/// state the bench is in and on what the caller holds there: `amount` of
/// `input`, at its quote, by a trader whose wallet holds the least a
/// wallet can and what a buy in SOL spends.
///
/// Asked one atom more, it is refused. Its limit is the request's. The
/// payer's instructions run first: the creation of the accumulator last,
/// and before it a transfer to the curve of what it lacks, where it lacks
/// anything. That transfer is what the program takes for the curve from a
/// trader that pays for itself on the same state ([`the_traders_own`]),
/// to the lamport, and the curve is left with what that trade leaves it.
/// The trade runs and is held as every swap is; the payer pays what the
/// leg declares, to the lamport where the account was missing; the
/// trader gives and receives the swap's amounts and nothing else; and the
/// accumulator is there after it.
fn another_wallet_pays(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    pool: &dyn Pool,
    knows: Accumulator,
    input: &Address,
    (amount, quoted): (u64, u64),
) -> Paid {
    let (payer, trader, curve) = (bench.payer, bench.trader, pool.key());
    assert_ne!(payer, trader, "{what}");
    let pair = pool.pair();
    let side = pair.side(input).unwrap();
    let buy = *input == pair.quote.mint;
    let accumulator = program::user_volume_accumulator(&trader).unwrap();
    let rent = bench
        .svm
        .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
    // The least a wallet holds: the rent of an account with no data.
    let least = bench.svm.minimum_balance_for_rent_exemption(0);
    let was_there = bench
        .account(&accumulator)
        .is_some_and(|a| a.owner == program::PROGRAM);
    if !side.native {
        bench
            .fund(&trader, &side.mint, &side.token_program, amount)
            .unwrap();
    }
    let (for_the_curve, the_curve_after) =
        the_traders_own(what, case, bench, pool, knows, input, (amount, quoted));
    // The trader's wallet: the least there is, and the spend where it is
    // spent in SOL.
    let mut wallet_of_the_trader = bench.account(&trader).unwrap();
    wallet_of_the_trader.lamports = least + if side.native { amount } else { 0 };
    bench.svm.set_account(trader, wallet_of_the_trader).unwrap();
    let req = request(bench, pool, input, amount, quoted, Mode::ExactIn);
    assert_eq!((req.payer, req.trader), (payer, trader), "{what}");
    let built = |req: &LegReq| {
        leg_for(bench, pool, req, knows).unwrap_or_else(|decline| panic!("{what}: {decline}"))
    };
    let short = built(&short_by_an_atom(&req));
    venue_refuses(bench, pool, &req, &short, past_its_limit(pool, &req))
        .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
    let leg = built(&req);
    assert_eq!(
        leg.swap.data[16..24],
        quoted.to_le_bytes(),
        "{what}: the limit in the instruction"
    );
    // What the payer's instructions are: the creation last, and before it
    // what the curve lacks, where it lacks anything.
    let lacking = leg
        .payer_rent
        .checked_sub(rent)
        .unwrap_or_else(|| panic!("{what}: declares {}", leg.payer_rent));
    let init = leg.before.last().unwrap_or_else(|| panic!("{what}"));
    assert_eq!(
        (init.program_id, init.accounts[0].pubkey),
        (program::PROGRAM, payer),
        "{what}: the creation is the payer's"
    );
    if lacking == 0 {
        assert_eq!(leg.before.len(), 1, "{what}");
    } else {
        assert_eq!(leg.before.len(), 2, "{what}");
        let sent = &leg.before[0];
        assert_eq!(
            (
                sent.program_id,
                sent.accounts[0].pubkey,
                sent.accounts[1].pubkey
            ),
            (SYSTEM_PROGRAM, payer, curve),
            "{what}: what the curve lacks is sent by the payer"
        );
        assert_eq!(sent.data[4..], lacking.to_le_bytes(), "{what}");
    }
    // What is sent is the program's number, not the leg's: what it takes
    // for the curve from a trader that pays for itself.
    let sent = sent_to(&leg, &curve);
    assert_eq!(
        i128::from(sent),
        for_the_curve,
        "{what}: what the payer sends the curve, against what the program takes for it from a \
         trader that pays for itself"
    );
    let to_make = creations(bench, &leg);
    let outcome = bench
        .run(&leg)
        .unwrap_or_else(|why| panic!("{what}: quoted {quoted}: {why}"));
    let ran = Ran {
        leg,
        outcome,
        creations: to_make,
    };
    holds(bench, case, pool, &req, &ran, (amount, quoted))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(ran.outcome.signers, [payer, trader], "{what}");
    // The payer paid the account where it was missing, and what the curve
    // lacked: to the lamport.
    assert_eq!(
        lamports_beyond(bench, pool, &req, &ran, (amount, quoted)),
        i128::from(lacking + if was_there { 0 } else { rent }),
        "{what}: what the payer paid for the venue"
    );
    // Nothing more stayed on the curve than where the trader pays.
    assert_eq!(
        bench.account(&curve).unwrap().lamports,
        the_curve_after,
        "{what}: the curve after the trade, against the same trade the trader paid for itself"
    );
    // The trader: the swap's amounts, and nothing else.
    let received = if pair.quote.native && !buy { quoted } else { 0 };
    assert_eq!(
        bench.account(&trader).unwrap().lamports,
        least + received,
        "{what}: the trader's wallet"
    );
    if buy {
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(quoted),
            "{what}: the tokens received"
        );
    } else {
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.source),
            -i128::from(amount),
            "{what}: the tokens given"
        );
        if !pair.quote.native {
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted),
                "{what}: the quote tokens received"
            );
        }
    }
    let made = bench.account(&accumulator).unwrap();
    assert_eq!(
        (made.owner, made.data.len()),
        (program::PROGRAM, ACCUMULATOR_LEN),
        "{what}"
    );
    Paid {
        sent,
        was_there,
        second_family: [
            program::instruction::SELL_V2,
            program::instruction::BUY_EXACT_QUOTE_IN_V2,
        ]
        .contains(&ran.leg.swap.data[..8].try_into().unwrap()),
    }
}

/// **Another wallet pays what the venue charges too.** The program takes
/// the rent of the account it keeps of a trader's volume, and what a
/// curve lacks of its own rent, from the trader's lamports inside the
/// trade. A leg built for another payer has the payer pay both ahead of
/// the trade: the program's own creation of the account, which takes
/// nothing where the account is there, also for a caller that does not
/// hold it; and a transfer to the curve of what it lacks.
///
/// The trader's wallet holds the least a wallet can, and what a buy in
/// SOL spends: not one lamport for the venue. Every buy and sale runs, on
/// curves quoted in SOL and in a token and in both families of
/// instructions; the trader gives and receives the swap's amounts and
/// nothing else; the payer pays what the leg declares, to the lamport
/// where the account was missing; what it sends the curve is what the
/// program takes for it from a trader that pays for itself on the same
/// state, to the lamport; and asked one atom more, each is refused: the
/// limit is the request's whoever pays ([`another_wallet_pays`]).
#[test]
fn another_wallet_pays_what_the_venue_charges_too() {
    let (mut buys, mut sales, mut cannot_pay) = (0, 0, 0);
    let (mut created, mut there_already, mut sent_to_the_curve, mut second_family) = (0, 0, 0, 0);
    let payer = wallet(3);
    for (name, case, fresh) in trading() {
        let trader = fresh.trader;
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        let curve = open(&fresh, &case).key();
        for (taken, knows, (buy, amount)) in [0u64, 1_400_000]
            .into_iter()
            .flat_map(|taken| {
                [
                    Accumulator::KnownAbsent,
                    Accumulator::NotHeldAndAbsent,
                    Accumulator::NotHeldAndThere,
                ]
                .map(|knows| (taken, knows))
            })
            .flat_map(|(taken, knows)| {
                [
                    (true, 30_000_000u64),
                    (false, FIRST_SALES[0]),
                    (false, FIRST_SALES[1]),
                ]
                .map(|trade| (taken, knows, trade))
            })
        {
            let mut bench = fresh.clone();
            bench.payer = payer;
            // The curve, with its lamports or short of its rent.
            let mut account = bench.account(&curve).unwrap();
            account.lamports -= taken;
            bench.svm.set_account(curve, account).unwrap();
            if knows == Accumulator::NotHeldAndThere {
                let init = trade::init_user_volume_accumulator(&payer, &trader, &accumulator);
                bench.send(&[init]).unwrap();
            }
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let side = if buy { pair.quote } else { pair.base };
            let what = format!(
                "{name}: {amount} of {}, {taken} lamports taken out of the curve, the accumulator \
                 {knows:?}, another wallet paying",
                side.mint
            );
            let Ok(quoted) = quote(
                &bench,
                &*pool,
                &side.mint,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            ) else {
                assert!(!buy, "{what}");
                cannot_pay += 1;
                continue;
            };
            let paid = another_wallet_pays(
                &what,
                &case,
                &mut bench,
                &*pool,
                knows,
                &side.mint,
                (amount, quoted.amount),
            );
            assert_eq!(
                paid.sent > 0,
                taken > 0 || grows_by(&fresh, &*pool) > 0,
                "{what}: a curve short of its rent"
            );
            assert_eq!(
                paid.was_there,
                knows == Accumulator::NotHeldAndThere,
                "{what}"
            );
            sent_to_the_curve += usize::from(paid.sent > 0);
            created += usize::from(!paid.was_there);
            there_already += usize::from(paid.was_there);
            second_family += usize::from(paid.second_family);
            if buy {
                buys += 1;
            } else {
                sales += 1;
            }
        }
    }
    println!(
        "{buys} buys and {sales} sales another wallet paid for, {cannot_pay} sales a curve \
         cannot pay; the payer created the accumulator in {created}, found it there in \
         {there_already}, and sent a curve what it lacked in {sent_to_the_curve}; \
         {second_family} of the second family"
    );
    assert_eq!(
        (buys, sales, cannot_pay),
        (66, 66, 66),
        "buys, sales, sales a curve cannot pay"
    );
    assert_eq!(
        (created, there_already, sent_to_the_curve, second_family),
        (88, 44, 90, 12),
        "the accumulator created by the payer, there already, curves sent what they lacked, \
         trades of the second family"
    );
}

/// What a feed's frames say of the curve of `case` at the moment `bench`
/// is in, written from its account as a feed publishes them: its closure,
/// its state with the balance of its token account, and its own creator
/// rate as its creation states it. The curve opened from them.
fn from_its_frames(bench: &Bench, case: &Case) -> Curve {
    let (key, mint) = curve_of(case);
    let pair = open(bench, case).pair();
    let account = BondingCurve::decode(&bench.account(&key).unwrap().data).unwrap();
    let decimals = |side: &Side| {
        if side.native {
            9
        } else {
            bench.account(&side.mint).unwrap().data[44]
        }
    };
    let closure = Closure {
        mint: mint.to_string(),
        quote_mint: pair.quote.mint.to_string(),
        base_token_program: pair.base.token_program.to_string(),
        quote_token_program: pair.quote.token_program.to_string(),
        creator: account.creator.unwrap_or_default().to_string(),
        is_cashback: account.is_cashback_coin.unwrap_or(false),
        is_mayhem_mode: account.is_mayhem_mode.unwrap_or(false),
        base_decimals: decimals(&pair.base),
        quote_decimals: decimals(&pair.quote),
    };
    let vault = dad_token::pda::ata(&key, &pair.base.token_program, &mint).unwrap();
    let in_the_vault = bench
        .account(&vault)
        .map(|vault| u64::from_le_bytes(vault.data[64..72].try_into().unwrap()));
    let state: State = serde_json::from_value(serde_json::json!({
        "virtualTokenReserves": account.virtual_token_reserves.to_string(),
        "virtualQuoteReserves": account.virtual_quote_reserves.to_string(),
        "realTokenReserves": account.real_token_reserves.to_string(),
        "realQuoteReserves": account.real_quote_reserves.to_string(),
        "complete": account.complete,
        "baseVault": in_the_vault.map(|held| held.to_string()),
    }))
    .unwrap();
    Curve::from_frame(
        key,
        &closure,
        &state,
        CreatorRate::Known(account.creator_fee_bps.unwrap_or(0)),
    )
    .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// **A curve opened from its frames, another wallet paying.** A reader
/// that follows a curve's frames does not hold its account's lamports.
/// Where another wallet pays, the leg reads the account for what the
/// curve lacks, and counts it on the account's own numbers: the frame's
/// reserves are of another moment.
///
/// The frames are of the recorded moment. The account is of another, on
/// written states: short of its rent or not, and on a curve quoted in SOL
/// its real reserves and its lamports moved together, up, and down where
/// the curve has the reserves, which moves no price. The curve from its
/// frames quotes as the curve opened from that account and builds the
/// same leg; and the trade runs as every trade another wallet pays for
/// ([`another_wallet_pays`]): what the payer sends the curve is what the
/// program takes for it from a trader that pays for itself on the same
/// state, and the trader gives and receives the swap's amounts and
/// nothing else.
#[test]
fn a_curve_from_its_frames_has_the_payer_send_what_its_account_lacks() {
    /// What the account's real reserves and lamports are moved by.
    const MOVED: u64 = 2_500_000;
    let (mut buys, mut sales, mut cannot_pay) = (0, 0, 0);
    let (mut sent_to_the_curve, mut moved_up, mut moved_down) = (0, 0, 0);
    let payer = wallet(3);
    for (name, case, fresh) in trading() {
        let framed = from_its_frames(&fresh, &case);
        let curve = framed.key();
        let pair = framed.pair();
        let reserves = state(&fresh, &framed).real_quote_reserves;
        // An account of the length before the creation-slot tax lacks the
        // rent of the forty bytes its trade grows it by.
        let short_of_its_length = fresh.account(&curve).unwrap().data.len() < BondingCurve::LEN;
        let moves: &[i128] = match (pair.quote.native, reserves >= MOVED) {
            (false, _) => &[0],
            (true, false) => &[0, MOVED as i128],
            (true, true) => &[0, MOVED as i128, -(MOVED as i128)],
        };
        for taken in [0u64, 1_400_000] {
            for &moved in moves {
                for (buy, amount) in [(true, 30_000_000u64), (false, FIRST_SALES[1])] {
                    let mut bench = fresh.clone();
                    bench.payer = payer;
                    // The account, at another moment than the frames.
                    let mut account = bench.account(&curve).unwrap();
                    let moved_by = |n: u64| u64::try_from(i128::from(n) + moved).unwrap();
                    let real_quote = u64::from_le_bytes(account.data[32..40].try_into().unwrap());
                    account.data[32..40].copy_from_slice(&moved_by(real_quote).to_le_bytes());
                    account.lamports = moved_by(account.lamports - taken);
                    bench.svm.set_account(curve, account).unwrap();
                    let opened = open(&bench, &case);
                    assert_eq!(
                        state(&bench, &*opened).real_quote_reserves != real_quote,
                        moved != 0,
                        "{name}"
                    );
                    let side = if buy { pair.quote } else { pair.base };
                    let what = format!(
                        "{name}: {amount} of {}, {taken} lamports taken out of the curve, its \
                         real reserves and lamports moved by {moved}, opened from its frames, \
                         another wallet paying",
                        side.mint
                    );
                    let Ok(quoted) = quote(
                        &bench,
                        &framed,
                        &side.mint,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    ) else {
                        assert!(!buy, "{what}");
                        cannot_pay += 1;
                        continue;
                    };
                    assert_eq!(
                        quote(
                            &bench,
                            &*opened,
                            &side.mint,
                            amount,
                            Mode::ExactIn,
                            Walk::WIDEST
                        ),
                        Ok(quoted),
                        "{what}: the quote of the curve opened from its account"
                    );
                    // The leg of the curve opened from its account, for a
                    // caller that holds the same.
                    let knows = Accumulator::NotHeldAndAbsent;
                    let req = request(
                        &bench,
                        &framed,
                        &side.mint,
                        amount,
                        quoted.amount,
                        Mode::ExactIn,
                    );
                    let from = |pool: &dyn Pool| {
                        leg_for(&bench, pool, &req, knows)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    };
                    assert_eq!(
                        from(&framed),
                        from(&*opened),
                        "{what}: the leg of the curve opened from its account"
                    );
                    let paid = another_wallet_pays(
                        &what,
                        &case,
                        &mut bench,
                        &framed,
                        knows,
                        &side.mint,
                        (amount, quoted.amount),
                    );
                    assert_eq!(
                        paid.sent > 0,
                        taken > 0 || short_of_its_length,
                        "{what}: a curve short of its rent"
                    );
                    sent_to_the_curve += usize::from(paid.sent > 0);
                    moved_up += usize::from(moved > 0);
                    moved_down += usize::from(moved < 0);
                    if buy {
                        buys += 1;
                    } else {
                        sales += 1;
                    }
                }
            }
        }
    }
    println!(
        "{buys} buys and {sales} sales on a curve opened from its frames, another wallet paying, \
         {cannot_pay} sales a curve cannot pay; a curve sent what it lacked in \
         {sent_to_the_curve}; the account's reserves moved up from the frames' in {moved_up}, \
         down in {moved_down}"
    );
    assert_eq!(
        (buys, sales, cannot_pay),
        (46, 20, 26),
        "buys, sales, sales a curve cannot pay"
    );
    assert_eq!(
        (sent_to_the_curve, moved_up, moved_down),
        (45, 20, 16),
        "curves sent what they lacked, accounts whose reserves moved up from the frames', down"
    );
}

/// How a curve's account is short of its rent, on a written state.
#[derive(Debug, Clone, Copy)]
enum Short {
    /// Cut to a length the program has not brought it to its current one
    /// from yet, holding the rent of that length.
    Cut(usize),
    /// At its length, with lamports taken out.
    Taken(u64),
}

/// **A curve's account short of its rent in the other ways**, another
/// wallet paying. An account of an older length, which the program brings
/// to its current one in the trade and wants the rent of: cut to 166
/// bytes, the length before the creation-slot tax, and to 150, and on a
/// curve quoted in SOL to 81 and to the 49 bytes of the
/// first curves, which have no creator, holding the rent of its own
/// length. And an account short of its rent by a lamport and by 250,000.
/// On the curve opened from its account and on the one opened from frames
/// of the same moment, the trade runs as every trade another wallet pays
/// for ([`another_wallet_pays`]): what the payer sends the curve is what
/// the program takes for it from a trader that pays for itself on the
/// same state, to the lamport, and both are paid the module's quote,
/// which on one of the first curves charges no creator's fee. After the
/// trade the account is of today's length, and one of the first curves
/// has the zero key for its creator.
#[test]
fn a_curve_short_by_its_length_or_by_a_little_has_the_payer_send_what_it_lacks() {
    let (mut buys, mut sales, mut cannot_pay, mut sent_to_the_curve) = (0, 0, 0, 0);
    let mut first_curves = 0;
    let payer = wallet(3);
    for (name, case, fresh) in trading() {
        let curve = open(&fresh, &case).key();
        let mut shorts = vec![
            Short::Cut(150),
            Short::Cut(166),
            Short::Taken(1),
            Short::Taken(250_000),
        ];
        if open(&fresh, &case).pair().quote.native {
            shorts.insert(0, Short::Cut(81));
            shorts.insert(0, Short::Cut(BondingCurve::FIRST_LEN));
        }
        for short in shorts {
            for from_frames in [false, true] {
                for (buy, amount) in [(true, 30_000_000u64), (false, FIRST_SALES[1])] {
                    let mut bench = fresh.clone();
                    bench.payer = payer;
                    let mut account = bench.account(&curve).unwrap();
                    match short {
                        Short::Cut(len) => {
                            let rent = |len| bench.svm.minimum_balance_for_rent_exemption(len);
                            account.lamports -= rent(account.data.len()) - rent(len);
                            account.data.truncate(len);
                        }
                        Short::Taken(taken) => account.lamports -= taken,
                    }
                    bench.svm.set_account(curve, account).unwrap();
                    let pool: Arc<dyn Pool> = if from_frames {
                        Arc::new(from_its_frames(&bench, &case))
                    } else {
                        open(&bench, &case)
                    };
                    let pair = pool.pair();
                    let side = if buy { pair.quote } else { pair.base };
                    let what = format!(
                        "{name}: {amount} of {}, the curve's account {short:?}, opened from its \
                         frames {from_frames}, another wallet paying",
                        side.mint
                    );
                    let Ok(quoted) = quote(
                        &bench,
                        &*pool,
                        &side.mint,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    ) else {
                        assert!(!buy, "{what}");
                        cannot_pay += 1;
                        continue;
                    };
                    let paid = another_wallet_pays(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        Accumulator::NotHeldAndAbsent,
                        &side.mint,
                        (amount, quoted.amount),
                    );
                    sent_to_the_curve += usize::from(paid.sent > 0);
                    // The program brought the account to its current
                    // length; one of the first curves has no creator.
                    let after = bench.account(&curve).unwrap();
                    assert_eq!(
                        after.data.len(),
                        BondingCurve::LEN,
                        "{what}: the length after"
                    );
                    if let Short::Cut(BondingCurve::FIRST_LEN) = short {
                        assert_eq!(
                            BondingCurve::decode(&after.data).unwrap().creator,
                            Some(Address::default()),
                            "{what}: the creator after"
                        );
                        first_curves += 1;
                    }
                    if buy {
                        buys += 1;
                    } else {
                        sales += 1;
                    }
                }
            }
        }
    }
    println!(
        "{first_curves} of them on an account of the first curves' length; \
         {buys} buys and {sales} sales on a curve's account short by its length or by a little, \
         another wallet paying, {cannot_pay} sales a curve cannot pay; a curve sent what it \
         lacked in {sent_to_the_curve}"
    );
    assert_eq!(
        (buys, sales, cannot_pay, sent_to_the_curve),
        (116, 44, 72, 132),
        "buys, sales, sales a curve cannot pay, curves sent what they lacked"
    );
    assert_eq!(
        first_curves, 20,
        "trades on an account of the first curves' length"
    );
}

/// The lengths a curve's account is cut to between the 81 bytes of a
/// curve with a creator and the 150 of the first extension: the ends of
/// the fields the module reads after the creator, and a byte either side
/// of where a curve's own creator rate ends; and past it, the 166 bytes
/// of every curve before the creation-slot tax, the end of the slot of
/// its creation and a byte short of today's 206.
const CUT_LENGTHS: [usize; 13] = [
    82, 83, 115, 122, 123, 124, 125, 133, 141, 149, 166, 174, 205,
];

/// Cuts the curve's account to `len` bytes, holding the rent of that
/// length: an account of an older length, written.
fn cut_to(bench: &mut Bench, curve: &Address, len: usize) {
    let mut account = bench.account(curve).unwrap();
    let rent = |len| bench.svm.minimum_balance_for_rent_exemption(len);
    account.lamports -= rent(account.data.len()) - rent(len);
    account.data.truncate(len);
    bench.svm.set_account(*curve, account).unwrap();
}

/// **A curve's account of any older length pays the quote, the trader
/// paying for itself.** The program brings an account to today's length
/// at its next trade; the module reads a field the bytes do not reach as
/// one the curve predates. The states are written: every curve that
/// trades, its account cut to each of [`CUT_LENGTHS`] (a curve quoted in a
/// token from 115 bytes on: shorter, its quote mint would be cut), holding
/// the rent of its length. A buy and a sale pay the module's quote to the
/// atom, the rent the leg declares is what the program takes for it, and
/// the account is of today's length after.
#[test]
fn a_curve_of_any_older_length_pays_the_quote() {
    let (mut buys, mut sales, mut cannot_pay) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let curve = pool.key();
        let native = pool.pair().quote.native;
        let recorded_len = fresh.account(&curve).unwrap().data.len();
        for len in CUT_LENGTHS {
            // A curve quoted in a token keeps its quote mint, and a cut
            // is shorter than the account recorded.
            if (!native && len < 115) || len >= recorded_len {
                continue;
            }
            let mut cut = fresh.clone();
            cut_to(&mut cut, &curve, len);
            let name = format!("{name}, cut to {len} bytes");
            let mut bench = cut.clone();
            buy(&name, &case, &mut bench, 30_000_000);
            assert_eq!(
                bench.account(&curve).unwrap().data.len(),
                BondingCurve::LEN,
                "{name}: the length after a buy"
            );
            buys += 1;
            let pool = open(&cut, &case);
            let tokens = FIRST_SALES[0];
            if let Err(refusal) = quote(
                &cut,
                &*pool,
                &pool.pair().base.mint,
                tokens,
                Mode::ExactIn,
                Walk::WIDEST,
            ) {
                assert_eq!(refusal, Refusal::NoDepth, "{name}: a sale of {tokens}");
                cannot_pay += 1;
                continue;
            }
            let mut bench = cut.clone();
            sell(&name, &case, &mut bench, tokens);
            assert_eq!(
                bench.account(&curve).unwrap().data.len(),
                BondingCurve::LEN,
                "{name}: the length after a sale"
            );
            sales += 1;
        }
    }
    assert_eq!(
        (buys, sales, cannot_pay),
        (117, 81, 36),
        "buys, sales, sales a curve cannot pay"
    );
}

/// **A curve with a creator rate of its own, its account cut to 123
/// bytes, is charged the fee program's rate.** The rate is the eight
/// bytes from 115, and an account of 123 bytes holds them whole; the
/// program reads them from 124 bytes on, and at 123 it charges the fee
/// program's creator rate, lower on the recorded curves. The module reads
/// the rate where the program does (`BondingCurve::OWN_RATE_LEN`). Written
/// on the three curves quoted in a token, each with a rate of its own of
/// 100 basis points: the cut curve has no rate of its own for the
/// module, and a buy and a sale pay its quote to the atom, which is more
/// than the quote of the whole account. A buy of 30,000,000 pays
/// 452,638,729 tokens on the first, where the whole account's rate would
/// have it quote 449,530,867.
#[test]
fn a_curve_with_its_own_creator_rate_cut_to_123_bytes_pays_what_the_module_quoted() {
    let mut looked_at = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        if state(&fresh, &*pool).creator_fee_bps.unwrap_or(0) == 0 {
            continue;
        }
        let whole = pool;
        let mut cut = fresh.clone();
        cut_to(&mut cut, &whole.key(), 123);
        let pool = open(&cut, &case);
        assert_eq!(
            state(&cut, &*pool).creator_fee_bps,
            None,
            "{name}, cut to 123 bytes: the curve's own rate"
        );
        let pair = pool.pair();
        for (input, amount) in [
            (pair.quote.mint, 30_000_000u64),
            (pair.base.mint, FIRST_SALES[0]),
        ] {
            let what = format!("{name}, cut to 123 bytes: {amount} of {input}");
            let quoted = match quote(&cut, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                Ok(quoted) => quoted,
                // A curve that holds nine atoms of its quote pays no sale.
                Err(Refusal::NoDepth) if input == pair.base.mint => continue,
                Err(refusal) => panic!("{what}: {refusal}"),
            };
            let mut bench = cut.clone();
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted.amount),
                "{what}: received against the quote"
            );
            // The whole account's rate is the higher one: its quote of the
            // same trade is lower, and the program does not pay that.
            let at_its_own_rate =
                quote(&fresh, &*whole, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .unwrap_or_else(|refusal| panic!("{what}, the whole account: {refusal}"));
            assert!(
                at_its_own_rate.amount < quoted.amount,
                "{what}: {} at the curve's own rate, {} at the fee program's",
                at_its_own_rate.amount,
                quoted.amount
            );
            println!(
                "{what}: {} at the fee program's rate, {} at the curve's own",
                quoted.amount, at_its_own_rate.amount
            );
            looked_at += 1;
        }
    }
    assert_eq!(looked_at, 5, "trades on a curve cut to 123 bytes");
}

/// The lengths a curve's account is cut to around the fees it holds: a
/// byte before the creator's fee is whole, every length from there to the
/// one the program reads the two fees from, and a byte past it.
const HELD_FEE_CUTS: [usize; 11] = [132, 133, 134, 135, 136, 137, 138, 139, 140, 141, 142];

/// **The fees a curve holds are owed from an account of 141 bytes on.**
/// The creator's and the protocol's fees a curve keeps until they are
/// swept are the sixteen bytes from 125 of its account. The program reads
/// the two together, from an account of 141 bytes on: an account of 133
/// to 140 bytes has the creator's eight bytes whole, and the program
/// counts no fee on it. The module reads them where the program does
/// (`BondingCurve::HELD_FEES_LEN`).
///
/// The states are written, on the six curves quoted in SOL that trade
/// but the one in its coin's creation slot, where a fee the curve holds
/// is lamports it owes: the two that hold fees as recorded, 501,883
/// lamports and none, and 9,639,619 and 15,262,725, and the other four
/// with 50,000 and 30,000 written. Each is cut to every length
/// of [`HELD_FEE_CUTS`], holding the rent of its length and its real
/// reserves, with the lamports of the fees written in it and without
/// them.
///
/// The number is the program's rule, counted here and not taken from the
/// module: the rent of the bytes the trade adds, and from 141 bytes on
/// the two fees, less what the account holds beyond the rent of its
/// length and its reserves. A buy the trader pays for itself is taken
/// that, to the lamport, and its leg declares it; and the account after
/// the trade counts the fees written in it only from 141 bytes on:
/// shorter, it counts this trade's alone. Another wallet paying sends the
/// curve that number, which is what the program takes for it from a
/// trader that pays for itself ([`another_wallet_pays`]).
///
/// Two states lack more than a payer is sent after (the module's page):
/// the curve that holds the most fees as recorded, at 141 and at 142
/// bytes without their lamports, is behind by them, more than the rent
/// of a whole account. The payer's leg is declined; the trader that pays
/// for itself is taken that rent and no more, and its leg declares it.
#[test]
fn a_curve_cut_inside_the_fees_it_holds_owes_them_from_141_bytes_on() {
    let payer = wallet(3);
    let spend = 30_000_000;
    let (mut looked_at, mut holding_recorded_fees, mut declined) = (0, 0, 0);
    let (mut taken_a_fee, mut sent_to_the_curve) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let (curve, pair) = (pool.key(), pool.pair());
        // Cut, the curve of a coin in its creation slot is one from before
        // the tax, which its trade does not pay: the states of
        // `pumpfun-sol-206` cut, which are here.
        if !pair.quote.native || name == "pumpfun-creation-slot" {
            continue;
        }
        let recorded = state(&fresh, &*pool);
        let real = recorded.real_quote_reserves;
        let (creators, protocols) = match (
            recorded.creator_fee.unwrap(),
            recorded.protocol_fees.unwrap(),
        ) {
            (0, 0) => (50_000, 30_000),
            held => {
                holding_recorded_fees += 1;
                held
            }
        };
        let fees = creators + protocols;
        let rent = |len| fresh.svm.minimum_balance_for_rent_exemption(len);
        let (whole, accumulator) = (rent(BondingCurve::LEN), rent(ACCUMULATOR_LEN));
        // The curve's account at `len` bytes, the fees written in it,
        // holding the rent of that length, its reserves, and `beyond`.
        let written = |len: usize, beyond: u64| {
            let mut bench = fresh.clone();
            let mut account = bench.account(&curve).unwrap();
            account.data[125..133].copy_from_slice(&creators.to_le_bytes());
            account.data[133..141].copy_from_slice(&protocols.to_le_bytes());
            account.data.truncate(len);
            account.lamports = rent(len) + real + beyond;
            bench.svm.set_account(curve, account).unwrap();
            bench
        };
        // What this buy adds to the fees a curve counts, on the whole
        // account.
        let mut bench = written(BondingCurve::LEN, fees);
        buy(
            &format!("{name}, holding its fees"),
            &case,
            &mut bench,
            spend,
        );
        let after = state(&bench, &*pool);
        let added = (
            after.creator_fee.unwrap() - creators,
            after.protocol_fees.unwrap() - protocols,
        );
        for len in HELD_FEE_CUTS {
            for with_their_lamports in [true, false] {
                let beyond = if with_their_lamports { fees } else { 0 };
                let cut = written(len, beyond);
                let what = format!(
                    "{name}, holding fees of {creators} and {protocols}, cut to {len} bytes, {} \
                     their lamports",
                    if with_their_lamports {
                        "with"
                    } else {
                        "without"
                    }
                );
                // The program's rule.
                let (counted, read) = if len >= 141 {
                    (fees, (creators, protocols))
                } else {
                    (0, (0, 0))
                };
                let lacking = (whole - rent(len) + counted).saturating_sub(beyond);
                looked_at += 1;
                let pool = open(&cut, &case);
                // The trader pays for itself: `buy` holds what the
                // program took to what the leg declared, which is what
                // the account lacks and at most the rent of a whole one.
                let mut own = cut.clone();
                let (_, ran) = buy(&what, &case, &mut own, spend);
                assert_eq!(
                    ran.leg.payer_rent - accumulator,
                    lacking.min(whole),
                    "{what}: what the leg declares for the curve"
                );
                let after = state(&own, &*pool);
                assert_eq!(
                    (after.creator_fee, after.protocol_fees),
                    (Some(read.0 + added.0), Some(read.1 + added.1)),
                    "{what}: the fees the curve counts after the trade"
                );
                taken_a_fee += usize::from(counted > 0);
                // Another wallet pays.
                let mut paid = cut.clone();
                paid.payer = payer;
                if lacking > whole {
                    let req = request(&paid, &*pool, &pair.quote.mint, spend, 1, Mode::ExactIn);
                    assert!(
                        matches!(
                            pool.leg(&req, &paid.chain(), &paid.clock()),
                            Err(Decline::Layout(_))
                        ),
                        "{what}: another wallet paying, an account that lacks {lacking}"
                    );
                    declined += 1;
                    continue;
                }
                let quoted = quote(
                    &paid,
                    &*pool,
                    &pair.quote.mint,
                    spend,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let sent = another_wallet_pays(
                    &what,
                    &case,
                    &mut paid,
                    &*pool,
                    Accumulator::KnownAbsent,
                    &pair.quote.mint,
                    (spend, quoted.amount),
                )
                .sent;
                assert_eq!(sent, lacking, "{what}: what the payer sends the curve");
                sent_to_the_curve += usize::from(sent > 0);
            }
        }
    }
    println!(
        "{looked_at} accounts cut inside the fees they hold, {holding_recorded_fees} curve \
         holding fees as recorded: the program counted the fees in {taken_a_fee}; \
         {declined} lack more than a payer is sent after, and the payer sent the curve what \
         it lacked in {sent_to_the_curve} of the others"
    );
    assert_eq!(
        (looked_at, holding_recorded_fees, declined),
        (132, 3, 4),
        "accounts looked at, curves holding fees as recorded, accounts that lack more than a \
         payer is sent after"
    );
    assert_eq!(
        (taken_a_fee, sent_to_the_curve),
        (24, 110),
        "accounts whose fees the program counted, accounts the payer sent what they lacked"
    );
}

/// The chain, but for one account whose lamports the caller's copy holds
/// at another number.
struct Lamports<'a>(Chain<'a>, Address, u64);

impl Accounts for Lamports<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.0.get(key) {
            Held::Present(mut account) if *key == self.1 => {
                account.lamports = self.2;
                Held::Present(account)
            }
            other => other,
        }
    }
}

/// The chain, but for the `Rent` sysvar, which the caller's copy holds at
/// another number and threshold: its rate is the one times the other.
struct RentAt<'a>(Chain<'a>, u64, f64);

impl Accounts for RentAt<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.0.get(key) {
            Held::Present(mut account) if *key == RENT_SYSVAR => {
                let mut data = account.data.to_vec();
                data[..8].copy_from_slice(&self.1.to_le_bytes());
                data[8..16].copy_from_slice(&self.2.to_le_bytes());
                account.data = data.into();
                Held::Present(account)
            }
            other => other,
        }
    }
}

/// **A caller's copy of a curve whose lamports are behind its data**,
/// another wallet paying. What the leg sends the curve is counted on the
/// caller's copy, and the program keeps what it is sent. Unbounded, a
/// copy of a curve quoted in SOL that holds a SOL less than the curve
/// would have the payer send that SOL, less what the curve holds beyond
/// its rent and what it owes; and one that holds nothing, the curve's
/// rent and all the curve owes, its real reserves too, which on one of
/// the recorded curves is tens of SOL.
///
/// A leg sends at most the rent of an account of today's length (the
/// module's page). This proof holds every copy to the number counted
/// here, not to the module's: what the copy lacks is that rent and what
/// the curve owes, less what the copy holds; where that is the rent or
/// less the leg sends it, to the lamport, and past it no leg is built,
/// by the curve opened from the copy and by the one opened from its
/// frames alike.
///
/// The account itself, of every recorded curve, the complete one too,
/// lacks nothing once it is of today's length, and is sent nothing; an
/// account of the 166 bytes of every curve before the creation-slot tax
/// is sent the rent of the forty bytes its trade adds, and is held so
/// grown after. Then the copies, of every curve that trades. One short
/// of the account by that rent lacks it, less what the account holds
/// beyond its rent and what it owes, which on the recorded accounts is
/// nothing. One that holds what the curve owes and no more lacks the
/// rent exactly, and sends it. On a curve quoted in SOL, a copy a lamport shorter than
/// that, one a SOL behind the account, where the account holds a SOL,
/// and one that holds nothing are declined. A curve quoted in a token
/// owes nothing: the copy that holds nothing is the one that lacks the
/// whole rent, it is sent it, and no copy of today's length is declined.
///
/// Every leg that sends runs on the true state and is held as every swap
/// is. There the curve lacked nothing: all the copy sent stays on the
/// curve, to the lamport, beside what the same trade leaves it where the
/// trader pays for itself ([`the_traders_own`]), and a curve quoted in a
/// token ends with twice its rent. That is the most a stale copy of the
/// account costs.
///
/// And a copy of the `Rent` sysvar: the rent is counted at the rate the
/// caller holds. A copy at 6,960 lamports a byte, the highest the chain
/// has charged, where the chain's is 5,080, has the payer send an account
/// that lacks nothing the difference on its (128 + 206) bytes, 627,920
/// lamports, less what the account holds beyond its rent and what it
/// owes; the trade runs, and they stay on the curve. So does a copy that
/// spells the same rate 3,480 at a threshold of two. That is the most a
/// wrong copy of the sysvar costs: a copy that says more, 6,961 or
/// 1,000,000,000 a byte, or 3,481 at a threshold of two, gives no rate,
/// and no leg is built on it, whoever pays and whichever way the curve
/// was opened.
///
/// The other way round the copy says less than the chain, which only a
/// rise of the chain's rate makes: the chain at 6,960 and the copy still
/// at 5,080. Nothing is sent to a curve the copy says lacks nothing; the
/// program takes the 627,920 the curve lacks at the chain's rate, less
/// what it holds beyond, from the trader, who is not the payer; and where
/// that would leave the trader's wallet under its own rent, the runtime
/// refuses the trade.
#[test]
fn a_copy_of_a_curve_behind_its_lamports_sends_no_more_than_a_curve_can_lack() {
    let payer = wallet(3);
    let spend = 30_000_000;
    let (mut lacking_nothing, mut looked_at, mut declined, mut sent) = (0, 0, 0, 0);
    let (mut twice_its_rent, mut at_another_rate) = (0, 0);
    let (mut above_the_highest, mut below_the_chains) = (0, 0);
    let mut grown_first = 0;
    for (name, case, as_recorded) in recorded(CASES) {
        let (curve, mint) = curve_of(&case);
        // An account of the length before the creation-slot tax lacks the
        // rent of the forty bytes its next trade grows it by, and another
        // wallet sends it that, to the lamport. The rest is held on the
        // account as that trade leaves its length.
        let fresh = {
            let mut account = as_recorded.account(&curve).unwrap();
            let len = account.data.len();
            if len < BondingCurve::LEN {
                let rent = |len| as_recorded.svm.minimum_balance_for_rent_exemption(len);
                let grows_by = rent(BondingCurve::LEN) - rent(len);
                assert_eq!(grows_by, 203_200, "{name}");
                let opened = open(&as_recorded, &case);
                let mut paid = as_recorded.clone();
                paid.payer = payer;
                let any = request(
                    &paid,
                    &*opened,
                    &opened.pair().quote.mint,
                    spend,
                    1,
                    Mode::ExactIn,
                );
                let leg = opened
                    .leg(&any, &paid.chain(), &paid.clock())
                    .unwrap_or_else(|decline| panic!("{name}: {decline}"));
                assert_eq!(
                    sent_to(&leg, &curve),
                    grows_by,
                    "{name}: what the payer sends an account of {len} bytes"
                );
                grown_first += 1;
                let mut grown = as_recorded.clone();
                account.lamports += grows_by;
                account.data.resize(BondingCurve::LEN, 0);
                grown.svm.set_account(curve, account).unwrap();
                grown
            } else {
                as_recorded
            }
        };
        let opened = open(&fresh, &case);
        let pair = opened.pair();
        let on_chain = state(&fresh, &*opened);
        let real = fresh.account(&curve).unwrap().lamports;
        // The rent of an account of today's length: the most a leg sends.
        let whole = fresh
            .svm
            .minimum_balance_for_rent_exemption(BondingCurve::LEN);
        let owed = if pair.quote.native {
            on_chain.real_quote_reserves
                + on_chain.creator_fee.unwrap()
                + on_chain.protocol_fees.unwrap()
        } else {
            0
        };
        // What the recorded account holds beyond its rent and what the
        // curve owes: it lacks nothing.
        let beyond = real
            .checked_sub(whole + owed)
            .unwrap_or_else(|| panic!("{name}: the recorded account is behind its data"));
        let mut paid = fresh.clone();
        paid.payer = payer;
        let any = request(&paid, &*opened, &pair.quote.mint, spend, 1, Mode::ExactIn);
        let leg = opened
            .leg(&any, &paid.chain(), &paid.clock())
            .unwrap_or_else(|decline| panic!("{name}: {decline}"));
        assert_eq!(
            sent_to(&leg, &curve),
            0,
            "{name}: what the payer sends an account that lacks nothing"
        );
        lacking_nothing += 1;
        if on_chain.complete {
            continue;
        }
        if !pair.quote.native {
            let trader = paid.trader;
            paid.fund(&trader, &pair.quote.mint, &pair.quote.token_program, spend)
                .unwrap();
        }
        let framed = from_its_frames(&fresh, &case);
        let quoted = quote(
            &paid,
            &*opened,
            &pair.quote.mint,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        let req = request(
            &paid,
            &*opened,
            &pair.quote.mint,
            spend,
            quoted.amount,
            Mode::ExactIn,
        );
        // What the curve lacks, as the program takes it from a trader
        // that pays for itself on the true state: nothing; and what that
        // trade leaves on the curve.
        let (for_the_curve, the_curve_after) = the_traders_own(
            &name,
            &case,
            &paid,
            &*opened,
            Accumulator::KnownAbsent,
            &pair.quote.mint,
            (spend, quoted.amount),
        );
        assert_eq!(for_the_curve, 0, "{name}: the account lacks nothing");
        // Runs `leg`, built on a copy, on the true state: what it sent
        // stays on the curve.
        let stays = |what: &str, pool: &dyn Pool, leg: Leg| {
            let mut bench = paid.clone();
            let to_the_curve = sent_to(&leg, &curve);
            let creations = creations(&bench, &leg);
            let outcome = bench
                .run(&leg)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let ran = Ran {
                leg,
                outcome,
                creations,
            };
            holds(&bench, &case, pool, &req, &ran, (spend, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let after = bench.account(&curve).unwrap().lamports;
            assert_eq!(
                after - the_curve_after,
                to_the_curve,
                "{what}: what stays on the curve beyond what the trader's own trade leaves it"
            );
            after
        };

        let mut copies = vec![real - whole, owed, 0];
        if pair.quote.native {
            copies.push(owed.checked_sub(1).expect("a curve quoted in SOL owes"));
            copies.extend(real.checked_sub(1_000_000_000));
        }
        copies.sort_unstable();
        copies.dedup();
        for held in copies {
            let what = format!(
                "{name}: the curve holds {real} lamports, the caller's copy {held}, another \
                 wallet paying"
            );
            let lacking = (whole + owed).saturating_sub(held);
            let copy = Lamports(paid.chain(), curve, held);
            let pool = MODULE
                .open(&MODULE.derive(&mint)[0], &copy)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let built = pool.leg(&req, &copy, &paid.clock());
            assert_eq!(
                framed.leg(&req, &copy, &paid.clock()),
                built,
                "{what}: the leg of the curve opened from its frames"
            );
            looked_at += 1;
            if lacking > whole {
                assert!(
                    matches!(built, Err(Decline::Layout(_))),
                    "{what}: a copy that lacks {lacking}: {built:?}"
                );
                declined += 1;
                continue;
            }
            let leg = built.unwrap_or_else(|decline| panic!("{what}: {decline}"));
            assert_eq!(
                sent_to(&leg, &curve),
                lacking,
                "{what}: what the payer sends the curve"
            );
            let after = stays(&what, &*pool, leg);
            if !pair.quote.native && held == 0 {
                assert_eq!(after, 2 * whole, "{what}: the curve after the trade");
                twice_its_rent += 1;
            }
            sent += 1;
        }

        // The caller's copy of the `Rent` sysvar at the highest rate the
        // chain has charged, in the two ways a sysvar spells it, the
        // curve's account as the chain has it.
        let at_that_rate = (128 + BondingCurve::LEN as u64) * 6_960;
        assert_eq!(at_that_rate - whole, 627_920, "{name}");
        for (says, threshold) in [(6_960u64, 1.0), (3_480, 2.0)] {
            let what = format!(
                "{name}: the caller's copy of the Rent sysvar at {says} a byte and a threshold \
                 of {threshold}"
            );
            let copy = RentAt(paid.chain(), says, threshold);
            let pool = MODULE
                .open(&MODULE.derive(&mint)[0], &copy)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let leg = pool
                .leg(&req, &copy, &paid.clock())
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            assert_eq!(
                framed.leg(&req, &copy, &paid.clock()).as_ref(),
                Ok(&leg),
                "{what}: the leg of the curve opened from its frames"
            );
            assert_eq!(
                sent_to(&leg, &curve),
                at_that_rate - whole - beyond,
                "{what}: what the payer sends a curve that lacks nothing"
            );
            stays(&what, &*pool, leg);
            at_another_rate += 1;
        }

        // A copy that says more than the highest rate the chain has
        // charged is not the chain's sysvar: no leg is built on it,
        // whoever pays, by either opening.
        for (says, threshold) in [(6_961u64, 1.0), (3_481, 2.0), (1_000_000_000, 1.0)] {
            let what = format!(
                "{name}: the caller's copy of the Rent sysvar at {says} a byte and a threshold \
                 of {threshold}"
            );
            let copy = RentAt(paid.chain(), says, threshold);
            let pool = MODULE
                .open(&MODULE.derive(&mint)[0], &copy)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let own = LegReq {
                payer: req.trader,
                ..req
            };
            for req in [&req, &own] {
                for pool in [&*pool, &framed as &dyn Pool] {
                    // Declined for the rate, and not as a sysvar that
                    // does not read.
                    assert_eq!(
                        pool.leg(req, &copy, &paid.clock()),
                        Err(Decline::Config(NoRate::AboveTheCeiling.reason())),
                        "{what}, {} paying",
                        req.payer
                    );
                }
            }
            above_the_highest += 1;
        }

        // The other way, which only a rise of the chain's rate makes: the
        // chain at 6,960 a byte and the caller's copy still at 5,080. The
        // copy says the curve lacks nothing, and nothing is sent; the
        // program takes what the curve lacks at the chain's rate from
        // the trader, who is not the payer; and the runtime refuses the
        // trade of a trader whose wallet it would leave under its own
        // rent, the transaction's second account.
        let what = format!(
            "{name}: the chain's rate at 6,960 a byte, the caller's copy of the Rent sysvar at \
             5,080"
        );
        let mut dearer = paid.clone();
        dearer
            .svm
            .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(6_960));
        let copy = RentAt(dearer.chain(), 5_080, 1.0);
        let pool = MODULE
            .open(&MODULE.derive(&mint)[0], &copy)
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let leg = pool
            .leg(&req, &copy, &dearer.clock())
            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
        assert_eq!(sent_to(&leg, &curve), 0, "{what}: what the payer sends");
        let trader = dearer.trader;
        let spent = if pair.quote.native { spend } else { 0 };
        let mut holding_it = dearer.clone();
        let before = holding_it.account(&trader).unwrap().lamports;
        holding_it
            .run(&leg)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            before - holding_it.account(&trader).unwrap().lamports,
            spent + 627_920 - beyond,
            "{what}: what left the trader's wallet"
        );
        // A wallet that holds the least a wallet can, and what the buy
        // spends.
        let mut wallet_of_the_trader = dearer.account(&trader).unwrap();
        wallet_of_the_trader.lamports = dearer.svm.minimum_balance_for_rent_exemption(0) + spent;
        dearer
            .svm
            .set_account(trader, wallet_of_the_trader)
            .unwrap();
        let why = dearer
            .run(&leg)
            .err()
            .unwrap_or_else(|| panic!("{what}: the trade of a trader that has not got it ran"));
        assert!(
            why.starts_with("InsufficientFundsForRent { account_index: 1 }"),
            "{what}: a trader that has not got it: {why}"
        );
        below_the_chains += 1;
    }
    println!("{grown_first} recorded accounts of 166 bytes are sent the rent of 40 more");
    assert_eq!(grown_first, 7, "recorded accounts of 166 bytes");
    println!(
        "{lacking_nothing} recorded accounts lack nothing; {looked_at} copies: {declined} \
         declined, {sent} sent what they lack, {twice_its_rent} of them a whole rent to a curve \
         quoted in a token; {at_another_rate} copies of the Rent sysvar at the highest rate the \
         chain has charged, {above_the_highest} above it and declined, {below_the_chains} below \
         the chain's"
    );
    assert_eq!(
        (lacking_nothing, looked_at, declined, sent),
        (12, 27, 15, 12),
        "recorded accounts that lack nothing, copies looked at, declined, sent what they lack"
    );
    assert_eq!(
        (twice_its_rent, at_another_rate),
        (4, 22),
        "curves quoted in a token left with twice their rent, copies of the Rent sysvar at \
         another rate"
    );
    assert_eq!(
        (above_the_highest, below_the_chains),
        (33, 11),
        "copies of the Rent sysvar above the highest rate the chain has charged, copies below \
         the chain's rate"
    );
}

/// **The most a payer sends a curve is the rent of an account of today's
/// length, whatever the length of the curve's own account.** The states
/// are written, and here they are the chain's: the caller holds the
/// account as it is.
///
/// Every curve quoted in SOL that trades, its account at the 49 bytes of
/// the first curves, at 81, at 150, at the 166 of every curve before the
/// creation-slot tax, at today's 206, and written longer than any the
/// program has made, 240 bytes, which the program leaves at that length
/// and wants the rent of. Each holds what the curve owes at that length
/// and none of the rent of today's (the longer one, the rent of the
/// bytes past today's too): it lacks that rent exactly, 1,696,720
/// lamports. The payer sends it, and the trade runs as every trade
/// another wallet pays for ([`another_wallet_pays`]): what is sent is
/// what the program takes for the curve from a trader that pays for
/// itself on the same state. A curve quoted in a token owes nothing, and
/// is here at 240 bytes, where its account can lack that much and hold a
/// lamport.
///
/// The same account a lamport shorter lacks more than a leg sends, and
/// no leg is built. The leg that sends the whole rent, run on it all the
/// same, does not settle the curve: the program takes the lamport from
/// the trader, who is not the payer. And the longer account holding what
/// the curve owes and nothing else lacks the rent of its own length,
/// 1,869,440: no leg is built for it either. The bound is the rent of
/// today's length, not of the account's own.
///
/// Each on the curve opened from its account and on the one opened from
/// frames of the same moment.
#[test]
fn a_curve_of_any_length_short_by_a_whole_rent_is_sent_it_and_short_by_more_is_declined() {
    /// Longer than any account the program has made.
    const LONGER: usize = 240;
    let payer = wallet(3);
    let spend = 30_000_000;
    let (mut sent_the_rent, mut declined, mut taken_of_the_trader) = (0, 0, 0);
    let (mut holding_one_lamport, mut longer_declined) = (0, 0);
    for (name, case, fresh) in trading() {
        let opened = open(&fresh, &case);
        let (curve, pair) = (opened.key(), opened.pair());
        let recorded = state(&fresh, &*opened);
        let rent = |len| fresh.svm.minimum_balance_for_rent_exemption(len);
        let today = rent(BondingCurve::LEN);
        assert_eq!((today, rent(LONGER)), (1_696_720, 1_869_440));
        for len in [
            BondingCurve::FIRST_LEN,
            81,
            150,
            166,
            BondingCurve::LEN,
            LONGER,
        ] {
            // What the curve owes, as the program counts it at that
            // length: its fees from 141 bytes on.
            let owed = match (pair.quote.native, len >= 141) {
                (false, _) => 0,
                (true, false) => recorded.real_quote_reserves,
                (true, true) => {
                    recorded.real_quote_reserves
                        + recorded.creator_fee.unwrap()
                        + recorded.protocol_fees.unwrap()
                }
            };
            // What the account holds when it lacks the rent of today's
            // length exactly.
            let short_by_the_rent = owed + rent(len.max(BondingCurve::LEN)) - today;
            if short_by_the_rent == 0 {
                // A curve quoted in a token, at today's length or shorter:
                // an account that holds nothing is no account.
                assert!(!pair.quote.native, "{name}");
                continue;
            }
            let written = |lamports: u64| {
                let mut bench = fresh.clone();
                bench.payer = payer;
                let mut account = bench.account(&curve).unwrap();
                account.data.resize(len, 0);
                account.lamports = lamports;
                bench.svm.set_account(curve, account).unwrap();
                if !pair.quote.native {
                    let trader = bench.trader;
                    bench
                        .fund(&trader, &pair.quote.mint, &pair.quote.token_program, spend)
                        .unwrap();
                }
                bench
            };
            let pool_of = |bench: &Bench, from_frames: bool| -> Arc<dyn Pool> {
                if from_frames {
                    Arc::new(from_its_frames(bench, &case))
                } else {
                    open(bench, &case)
                }
            };
            for from_frames in [false, true] {
                let what = format!(
                    "{name}: the curve's account of {len} bytes, opened from its frames \
                     {from_frames}, another wallet paying"
                );
                // Short by the rent of today's length: the payer sends it.
                let mut bench = written(short_by_the_rent);
                let pool = pool_of(&bench, from_frames);
                let quoted = quote(
                    &bench,
                    &*pool,
                    &pair.quote.mint,
                    spend,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let req = request(
                    &bench,
                    &*pool,
                    &pair.quote.mint,
                    spend,
                    quoted.amount,
                    Mode::ExactIn,
                );
                let sends_the_rent = leg_for(&bench, &*pool, &req, Accumulator::KnownAbsent)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                let paid = another_wallet_pays(
                    &what,
                    &case,
                    &mut bench,
                    &*pool,
                    Accumulator::KnownAbsent,
                    &pair.quote.mint,
                    (spend, quoted.amount),
                );
                assert_eq!(paid.sent, today, "{what}: what the payer sends the curve");
                sent_the_rent += 1;

                // A lamport shorter: no leg; and the leg that sends the
                // whole rent leaves the lamport to the trader.
                if short_by_the_rent == 1 {
                    holding_one_lamport += 1;
                } else {
                    let what = format!("{what}, short by the rent and a lamport");
                    let mut bench = written(short_by_the_rent - 1);
                    let pool = pool_of(&bench, from_frames);
                    let built = leg_for(&bench, &*pool, &req, Accumulator::KnownAbsent);
                    assert!(
                        matches!(built, Err(Decline::Layout(_))),
                        "{what}: {built:?}"
                    );
                    declined += 1;
                    let trader = bench.trader;
                    let before = bench.account(&trader).unwrap().lamports;
                    bench
                        .run(&sends_the_rent)
                        .unwrap_or_else(|why| panic!("{what}: sent the whole rent: {why}"));
                    assert_eq!(
                        before - bench.account(&trader).unwrap().lamports,
                        1 + if pair.quote.native { spend } else { 0 },
                        "{what}: sent the whole rent, what left the trader's wallet"
                    );
                    taken_of_the_trader += 1;
                }

                // Longer than today's, holding what the curve owes and
                // nothing else: it lacks the rent of its own length.
                if len > BondingCurve::LEN && owed > 0 {
                    let what = format!("{what}, holding what the curve owes and no rent");
                    let bench = written(owed);
                    let pool = pool_of(&bench, from_frames);
                    let built = leg_for(&bench, &*pool, &req, Accumulator::KnownAbsent);
                    assert!(
                        matches!(built, Err(Decline::Layout(_))),
                        "{what}: {built:?}"
                    );
                    longer_declined += 1;
                }
            }
        }
    }
    println!(
        "{sent_the_rent} accounts short by the rent of today's length were sent it; \
         {declined} a lamport shorter built no leg, and sent the whole rent all the same \
         {taken_of_the_trader} had the program take the lamport from the trader; \
         {holding_one_lamport} hold one lamport and are no account a lamport shorter; \
         {longer_declined} longer accounts that lack the rent of their own length built no leg"
    );
    assert_eq!(
        (sent_the_rent, declined, taken_of_the_trader),
        (92, 72, 72),
        "accounts sent the rent of today's length, a lamport shorter and declined, and the \
         lamport taken from the trader where the whole rent is sent all the same"
    );
    assert_eq!(
        (holding_one_lamport, longer_declined),
        (20, 14),
        "accounts that hold one lamport, longer accounts that lack the rent of their own length"
    );
}

/// **A minimum of zero.** The program refuses a buy that asks for no
/// tokens at least (`BuyZeroAmount`): that is why the minimum of an
/// exact-in buy is the request's and never less than one atom. It runs a
/// sale whose minimum is zero, in both families of instructions and on
/// curves quoted in SOL and in a token: a sale's minimum is the
/// request's, zero included.
#[test]
fn a_minimum_of_zero_is_refused_of_a_buy_and_taken_of_a_sale() {
    let (mut buys, mut sales, mut second_family) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let spend = 30_000_000;
        let what = format!("{name}: a buy of {spend} at any price");
        let quoted = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let mut bench = fresh.clone();
        let trader = bench.trader;
        if !pair.quote.native {
            bench
                .fund(&trader, &pair.quote.mint, &pair.quote.token_program, spend)
                .unwrap();
        }
        // A slippage of the whole: the request's minimum is zero.
        let req = LegReq {
            slippage_bps: 10_000,
            ..request(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                quoted.amount,
                Mode::ExactIn,
            )
        };
        assert_eq!(req.min_out(), 0, "{what}");
        // At its quote, the buy asked one atom more is refused.
        let at_quote = request(
            &bench,
            &*pool,
            &pair.quote.mint,
            spend,
            quoted.amount,
            Mode::ExactIn,
        );
        one_atom_short(&bench, &*pool, &at_quote, TOO_FEW_TOKENS)
            .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
        let leg = pool
            .leg(&req, &bench.chain(), &bench.clock())
            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
        assert_eq!(leg.swap.data.len(), 24, "{what}");
        assert_eq!(leg.swap.data[16..24], 1u64.to_le_bytes(), "{what}");
        // The same buy with the request's zero written: refused, for that.
        let mut zero = leg.clone();
        zero.swap.data[16..24].copy_from_slice(&0u64.to_le_bytes());
        let why = bench
            .clone()
            .run(&zero)
            .err()
            .unwrap_or_else(|| panic!("{what}: the program ran a buy at a minimum of zero"));
        assert!(
            is_the_venues(&why, &program::PROGRAM, BUY_ZERO_AMOUNT),
            "{what}: {why}"
        );
        // As the module built it, it runs and delivers the quote.
        let to_make = creations(&bench, &leg);
        let outcome = bench
            .run(&leg)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let ran = Ran {
            leg,
            outcome,
            creations: to_make,
        };
        holds(&bench, &case, &*pool, &req, &ran, (spend, quoted.amount))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(quoted.amount),
            "{what}"
        );
        buys += 1;

        // The sale of what was bought, at any price: the minimum the leg
        // writes is the request's zero, and the program runs it and pays
        // what the module quoted.
        let tokens = quoted.amount;
        let what = format!("{name}: a sale of {tokens} at any price");
        let pool = open(&bench, &case);
        let sale = quote(
            &bench,
            &*pool,
            &pair.base.mint,
            tokens,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let req = LegReq {
            slippage_bps: 10_000,
            ..request(
                &bench,
                &*pool,
                &pair.base.mint,
                tokens,
                sale.amount,
                Mode::ExactIn,
            )
        };
        assert_eq!(req.min_out(), 0, "{what}");
        // At its quote, the sale asked one atom more is refused.
        let at_quote = request(
            &bench,
            &*pool,
            &pair.base.mint,
            tokens,
            sale.amount,
            Mode::ExactIn,
        );
        one_atom_short(&bench, &*pool, &at_quote, TOO_LITTLE_PAID)
            .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
        let leg = pool
            .leg(&req, &bench.chain(), &bench.clock())
            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
        assert_eq!(leg.swap.data.len(), 24, "{what}");
        assert_eq!(leg.swap.data[16..24], 0u64.to_le_bytes(), "{what}");
        second_family += usize::from(leg.swap.data[..8] == program::instruction::SELL_V2);
        let had = bench.account(&trader).unwrap().lamports;
        let to_make = creations(&bench, &leg);
        let outcome = bench
            .run(&leg)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let ran = Ran {
            leg,
            outcome,
            creations: to_make,
        };
        holds(&bench, &case, &*pool, &req, &ran, (tokens, sale.amount))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert!(sale.amount > 0, "{what}");
        if pair.quote.native {
            assert_eq!(
                bench.account(&trader).unwrap().lamports,
                had + sale.amount - ran.outcome.fee,
                "{what}: the lamports the sale paid"
            );
        } else {
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(sale.amount),
                "{what}: the quote tokens the sale paid"
            );
        }
        sales += 1;
    }
    assert_eq!(
        (buys, sales, second_family),
        (11, 11, 1),
        "buys refused at a minimum of zero, sales run at it, of them the second family"
    );
}

/// **The curve a swap leaves is the curve the program leaves.** The
/// module says what a curve is after a swap, for the next swap of a
/// bundle or of a route that crosses it twice: every quote on that curve
/// is the quote on the curve opened again after the program ran the swap.
/// And every leg: the one a trader pays for itself and the one another
/// wallet pays for, each way, are the legs of the curve opened again, to
/// the byte and to the lamport of rent; and so are the legs of the curve
/// the same swap leaves on a curve opened from its frames. The recorded
/// accounts hold what their curves owe, and the swap settles them: the
/// next leg declares nothing for the curve, at any rate, and another
/// payer's reads no `Rent` sysvar to send it nothing.
#[test]
fn the_curve_a_swap_leaves_is_the_curve_the_program_leaves() {
    let (mut same, mut refused, mut same_legs) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, amount) in [
            (pair.quote.mint, 40_000_000u64),
            (pair.base.mint, 2_000_000_000),
        ] {
            let what = format!("{name}: after {amount} of {input}");
            let mut bench = fresh.clone();
            // A sale needs the coin, and a curve that pays it.
            let Ok(expected) = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                refused += 1;
                continue;
            };
            let (quoted, after) = pool
                .quote_after(&Query {
                    accounts: &fresh.chain(),
                    clock: &fresh.clock(),
                    input,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                })
                .expect("the module models the curve after a swap")
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            assert_eq!(quoted, expected, "{what}: the same quote");
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            let side = pair.side(&input).unwrap();
            if !side.native {
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
            }
            one_atom_short(&bench, &*pool, &req, past_its_limit(&*pool, &req))
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let reopened = open(&bench, &case);
            for next in [pair.quote.mint, pair.base.mint] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for amount in [1u64, 7_000, 3_000_000, 900_000_000, 50_000_000_000_000] {
                        // The curve the module left is asked on what the
                        // caller held before the swap; the one opened
                        // again, on the chain after it.
                        let modelled = quote(&fresh, &*after, &next, amount, mode, Walk::WIDEST);
                        let ran = quote(&bench, &*reopened, &next, amount, mode, Walk::WIDEST);
                        assert_eq!(modelled, ran, "{what}: then {amount} of {next}, {mode:?}");
                        same += 1;
                    }
                }
            }
            // The legs, on the chain as the swap left it: of the curve the
            // module left, opened from the account and from its frames,
            // and of the curve opened again.
            let framed = from_its_frames(&fresh, &case)
                .quote_after(&Query {
                    accounts: &fresh.chain(),
                    clock: &fresh.clock(),
                    input,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                })
                .expect("the module models the curve after a swap")
                .unwrap_or_else(|refusal| panic!("{what}, from its frames: {refusal}"))
                .1;
            for next in [pair.quote.mint, pair.base.mint] {
                for payer in [bench.trader, wallet(3)] {
                    let req = LegReq {
                        payer,
                        ..request(&bench, &*reopened, &next, 3_000_000, 1, Mode::ExactIn)
                    };
                    let again = reopened
                        .leg(&req, &bench.chain(), &bench.clock())
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    assert_eq!(
                        sent_to(&again, &reopened.key()),
                        0,
                        "{what}: the swap settled the curve"
                    );
                    for left in [&after, &framed] {
                        assert_eq!(
                            left.leg(&req, &bench.chain(), &bench.clock()).as_ref(),
                            Ok(&again),
                            "{what}: then a leg of {next}, {payer} paying"
                        );
                        // Settled at any rate: the leg reads no `Rent`
                        // sysvar to send the curve nothing.
                        let no_rent = Without(bench.chain(), RENT_SYSVAR);
                        let leg = left
                            .leg(&req, &no_rent, &bench.clock())
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                        assert_eq!(
                            sent_to(&leg, &reopened.key()),
                            0,
                            "{what}: then a leg of {next}, {payer} paying, without the Rent sysvar"
                        );
                        same_legs += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        (same, refused, same_legs),
        (360, 4, 144),
        "the same answers, swaps the curve refuses, the same legs"
    );
}

/// **The curve a swap leaves on an account behind what its curve owes
/// declares what the program takes next.** An account that holds less
/// than the curve owes has none of its rent. The program takes the rent
/// of the length the trade leaves it at, whole, and leaves the account as
/// far behind as it was: so the next trade is taken the rent again, or
/// what the account is behind by where that is less, and so on until
/// nothing is left to take. The curve the module says a swap leaves
/// carries that: what the account was behind by, which no trade's own
/// lamports change, and how many trades have taken a rent of it.
///
/// The states are written, on the seven curves quoted in SOL that trade
/// (a curve quoted in a token owes nothing, and no account of it is
/// behind): the account at the 49 bytes of the first curves, at the 166
/// of every curve before the creation-slot tax, at today's 206, and at
/// 240, longer than any the program has made, holding what
/// the curve owes at that length less nothing, a lamport, 1,000,000 and
/// 2,000,000, and none of its rent. Four trades in a row by a trader that
/// pays for itself, each built on the curve the one before leaves: two
/// buys, a sale where the curve can pay one, and a buy, in both families
/// of instructions. Each runs at its quote, held as every swap is, and
/// the program takes what its leg declares, which is the number counted
/// here from the rule and not taken from the module: the rent, then what
/// is left of what the account was behind by, the rent at most each
/// time. An account behind by 2,000,000 at 166 or 206 bytes is taken
/// 1,696,720, 1,696,720, 303,280 and nothing.
///
/// The leg of each trade is also, for the trader and for another payer,
/// the leg of the curve opened again from the account as the trade
/// before left it. So another payer is sent after the curve a swap
/// leaves by the rule of a curve just opened: what the account lacks,
/// where that is the rent of today's length or less, and no leg past it.
/// The second trade is run that way too, where a leg is built: the payer
/// sends what the account is behind by, and the trader gives and receives
/// its amounts and nothing else ([`another_wallet_pays`]).
///
/// From its frames a curve does not know its account: the caller holds
/// it, from before the swap, when the swap is applied, and the curve the
/// swap leaves carries the same. Its first trade is budgeted the rent of
/// today's length, which is what the program takes of these accounts at
/// today's length and shorter; the longer one is left to the curve
/// opened from its account.
#[test]
fn the_curve_a_swap_leaves_on_an_account_behind_what_it_owes_declares_what_the_program_takes_next()
{
    /// Longer than any account the program has made.
    const LONGER: usize = 240;
    let payer = wallet(3);
    let second = [
        program::instruction::BUY_EXACT_QUOTE_IN_V2,
        program::instruction::SELL_V2,
    ];
    let (mut chains, mut trades, mut sales, mut cannot_pay) = (0, 0, 0, 0);
    let (mut taken_again, mut second_family) = (0, 0);
    let (mut sent_by_a_payer, mut paid_by_a_payer, mut declined_a_payer) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let opened = open(&fresh, &case);
        let (curve, pair) = (opened.key(), opened.pair());
        if !pair.quote.native {
            continue;
        }
        let recorded = state(&fresh, &*opened);
        let rent = |len| fresh.svm.minimum_balance_for_rent_exemption(len);
        let today = rent(BondingCurve::LEN);
        for len in [BondingCurve::FIRST_LEN, 166, BondingCurve::LEN, LONGER] {
            // What the curve owes, as the program counts it at that
            // length: its fees from 141 bytes on.
            let owed = recorded.real_quote_reserves
                + if len >= 141 {
                    recorded.creator_fee.unwrap() + recorded.protocol_fees.unwrap()
                } else {
                    0
                };
            let its_rent = rent(len.max(BondingCurve::LEN));
            for short in [0u64, 1, 1_000_000, 2_000_000] {
                // An account holds a lamport at least.
                if short >= owed {
                    continue;
                }
                for from_frames in [false, true] {
                    if from_frames && len > BondingCurve::LEN {
                        continue;
                    }
                    let mut bench = fresh.clone();
                    let mut account = bench.account(&curve).unwrap();
                    account.data.resize(len, 0);
                    account.lamports = owed - short;
                    bench.svm.set_account(curve, account).unwrap();
                    // The trader's volume accumulator is there: no trade
                    // of the chain is taken anything for it.
                    let trader = bench.trader;
                    let accumulator = program::user_volume_accumulator(&trader).unwrap();
                    bench
                        .send(&[trade::init_user_volume_accumulator(
                            &trader,
                            &trader,
                            &accumulator,
                        )])
                        .unwrap();
                    let mut pool: Arc<dyn Pool> = if from_frames {
                        Arc::new(from_its_frames(&bench, &case))
                    } else {
                        open(&bench, &case)
                    };
                    let mut ran_before = 0u64;
                    for (buy, amount) in [
                        (true, 30_000_000u64),
                        (true, 20_000_000),
                        (false, FIRST_SALES[0]),
                        (true, 10_000_000),
                    ] {
                        let side = if buy { pair.quote } else { pair.base };
                        let what = format!(
                            "{name}: the curve's account of {len} bytes behind what it owes by \
                             {short}, opened from its frames {from_frames}: after {ran_before} \
                             trades, {amount} of {}",
                            side.mint
                        );
                        // The rule: what the account lacks now, and what
                        // this trade is taken of it.
                        let lacks = (its_rent + short).saturating_sub(ran_before * its_rent);
                        let taken = lacks.min(its_rent);
                        // The quote, and the curve this trade leaves, on
                        // the chain as it is before the trade.
                        let (quoted, after) = match pool
                            .quote_after(&Query {
                                accounts: &bench.chain(),
                                clock: &bench.clock(),
                                input: side.mint,
                                amount,
                                mode: Mode::ExactIn,
                                walk: Walk::WIDEST,
                            })
                            .expect("the module models the curve after a swap")
                        {
                            Ok(left) => left,
                            Err(refusal) => {
                                assert!(!buy, "{what}: {refusal}");
                                assert_eq!(refusal, Refusal::NoDepth, "{what}");
                                cannot_pay += 1;
                                continue;
                            }
                        };
                        let req = request(
                            &bench,
                            &*pool,
                            &side.mint,
                            amount,
                            quoted.amount,
                            Mode::ExactIn,
                        );
                        let paid = LegReq { payer, ..req };
                        // The legs of the curve the trade before left are
                        // the legs of the curve opened again.
                        if ran_before > 0 {
                            let again = open(&bench, &case);
                            for req in [&req, &paid] {
                                assert_eq!(
                                    pool.leg(req, &bench.chain(), &bench.clock()),
                                    again.leg(req, &bench.chain(), &bench.clock()),
                                    "{what}: the leg, against the curve opened again, {} paying",
                                    req.payer
                                );
                            }
                        }
                        // An account that held what its curve owed is
                        // settled by the first trade, at any rate: another
                        // payer's leg reads no `Rent` sysvar to send it
                        // nothing. One that held less is sent after at the
                        // rate the caller holds, and the leg names the
                        // sysvar.
                        if ran_before > 0 {
                            let no_rent = Without(bench.chain(), RENT_SYSVAR);
                            let built = pool.leg(&paid, &no_rent, &bench.clock());
                            if short == 0 {
                                let leg =
                                    built.unwrap_or_else(|decline| panic!("{what}: {decline}"));
                                assert_eq!(sent_to(&leg, &curve), 0, "{what}");
                            } else {
                                assert_eq!(
                                    built,
                                    Err(Decline::NotHeld(RENT_SYSVAR)),
                                    "{what}: a payer's leg without the Rent sysvar"
                                );
                            }
                        }
                        // Another payer, by the rule of a curve just opened.
                        match pool.leg(&paid, &bench.chain(), &bench.clock()) {
                            Ok(leg) => {
                                assert!(lacks <= today, "{what}: a payer's leg");
                                assert_eq!(
                                    sent_to(&leg, &curve),
                                    lacks,
                                    "{what}: what a payer sends the curve"
                                );
                                sent_by_a_payer += usize::from(lacks > 0);
                            }
                            Err(decline) => {
                                assert!(
                                    lacks > today && matches!(decline, Decline::Layout(_)),
                                    "{what}: a payer's leg: {decline}"
                                );
                                declined_a_payer += 1;
                            }
                        }
                        // The second trade, another wallet paying: what it
                        // sends settles the curve.
                        if ran_before == 1 && lacks <= today {
                            let mut sponsored = bench.clone();
                            sponsored.payer = payer;
                            let sent = another_wallet_pays(
                                &what,
                                &case,
                                &mut sponsored,
                                &*pool,
                                Accumulator::NotHeldAndThere,
                                &side.mint,
                                (amount, quoted.amount),
                            )
                            .sent;
                            assert_eq!(sent, lacks, "{what}: what the payer sent the curve");
                            paid_by_a_payer += 1;
                        }
                        // The trader pays for itself.
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        if buy {
                            assert_eq!(
                                ran.outcome.token_delta(&ran.leg.destination),
                                i128::from(quoted.amount),
                                "{what}: the tokens received"
                            );
                        }
                        assert_eq!(
                            lamports_beyond(&bench, &*pool, &req, &ran, (amount, quoted.amount)),
                            i128::from(ran.leg.payer_rent),
                            "{what}: what the program took against what the leg declares"
                        );
                        assert_eq!(
                            ran.leg.payer_rent, taken,
                            "{what}: what the leg declares for the curve"
                        );
                        taken_again += usize::from(ran_before > 0 && taken > 0);
                        second_family += usize::from(
                            second.contains(&ran.leg.swap.data[..8].try_into().unwrap()),
                        );
                        sales += usize::from(!buy);
                        trades += 1;
                        ran_before += 1;
                        pool = after;
                    }
                    chains += 1;
                }
            }
        }
    }
    println!(
        "{chains} chains of trades on an account behind what its curve owes: {trades} trades \
         the trader paid for, {sales} of them sales, {cannot_pay} sales a curve cannot pay, \
         {second_family} of the second family; {taken_again} trades after the first were \
         taken something for the curve; another payer would have sent the curve what it \
         lacked in {sent_by_a_payer} and was declined in {declined_a_payer}; \
         {paid_by_a_payer} second trades ran with another wallet paying"
    );
    assert_eq!(
        (chains, trades, sales, cannot_pay),
        (154, 616, 154, 0),
        "chains, trades, sales among them, sales a curve cannot pay"
    );
    assert_eq!(
        (taken_again, second_family),
        (140, 80),
        "trades after the first that were taken something for the curve, trades of the second \
         family"
    );
    assert_eq!(
        (sent_by_a_payer, declined_a_payer, paid_by_a_payer),
        (147, 147, 119),
        "legs of another payer that send the curve what it lacks, declined, second trades run \
         with another wallet paying"
    );
}

/// **A caller that does not hold the trader's volume accumulator**, for a
/// trader that pays for itself. The leg runs the program's creation
/// first, by the payer, as for another payer: the leg declares its rent,
/// paid ahead and never inside the trade (where the account is there the
/// creation takes nothing, and rent a trade may take would be room in a
/// native floor: `route_slack.rs`), and the program takes exactly that,
/// out of the wallet's lamports, before the sale is held to its minimum. That minimum is of
/// what the curve pays, not of what is left of it after the rent: the
/// leg's is the request's, the sale runs with no slippage allowed, and
/// asked for one atom more it is refused, where it pays less than that
/// rent and where it pays more, in both families of instructions.
#[test]
fn an_accumulator_the_caller_does_not_hold_is_created_first() {
    let (mut buys, mut sales, mut cannot_pay) = (0, 0, 0);
    // The sales on a curve quoted in SOL, by what they pay against the
    // accumulator's rent, and the ones a coin that pays cashback trades
    // with the second family of instructions.
    let (mut under_the_rent, mut over_the_rent, mut second_family) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let accumulator = program::user_volume_accumulator(&fresh.trader).unwrap();
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        for (input, amount) in [
            (pair.quote.mint, 30_000_000u64),
            (pair.base.mint, FIRST_SALES[0]),
            (pair.base.mint, FIRST_SALES[1]),
        ] {
            let buy = input == pair.quote.mint;
            let what = format!("{name}: {amount} of {input}, the accumulator not held");
            let mut bench = fresh.clone();
            let Ok(quoted) = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                cannot_pay += 1;
                continue;
            };
            let side = pair.side(&input).unwrap();
            if !side.native {
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
            }
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            assert_eq!(req.payer, req.trader, "{what}");
            let short = pool
                .leg(
                    &short_by_an_atom(&req),
                    &Without(bench.chain(), accumulator),
                    &bench.clock(),
                )
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            venue_refuses(&bench, &*pool, &req, &short, past_its_limit(&*pool, &req))
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let leg = pool
                .leg(&req, &Without(bench.chain(), accumulator), &bench.clock())
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            assert_eq!(
                leg.before
                    .last()
                    .map(|init| (init.program_id, init.data.as_slice())),
                Some((
                    program::PROGRAM,
                    &program::instruction::INIT_USER_VOLUME_ACCUMULATOR[..]
                )),
                "{what}: created first"
            );
            assert_eq!(
                leg.payer_rent,
                rent + grows_by(&fresh, &*pool),
                "{what}: the rent declared"
            );
            assert_eq!(leg.rent_ahead, rent, "{what}: the accumulator's, ahead");
            assert_eq!(
                leg.swap.data[16..24],
                quoted.amount.to_le_bytes(),
                "{what}: the limit in the instruction"
            );
            let creations = creations(&bench, &leg);
            let outcome = bench
                .run(&leg)
                .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
            let ran = Ran {
                leg,
                outcome,
                creations,
            };
            holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                lamports_beyond(&bench, &*pool, &req, &ran, (amount, quoted.amount)),
                i128::from(rent + grows_by(&fresh, &*pool)),
                "{what}: the trade took the accumulator's rent, and what the curve lacked"
            );
            let made = bench.account(&accumulator).unwrap();
            assert_eq!(
                (made.owner, made.data.len()),
                (program::PROGRAM, ACCUMULATOR_LEN)
            );
            if buy {
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(quoted.amount),
                    "{what}: the tokens received"
                );
                buys += 1;
            } else {
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.source),
                    -i128::from(amount)
                );
                if pair.quote.native {
                    under_the_rent += usize::from(quoted.amount < rent);
                    over_the_rent += usize::from(quoted.amount > rent);
                    second_family +=
                        usize::from(ran.leg.swap.data[..8] == program::instruction::SELL_V2);
                }
                sales += 1;
            }
        }
    }
    assert_eq!(
        (buys, sales, cannot_pay),
        (11, 11, 11),
        "buys, sales, sales a curve cannot pay"
    );
    assert_eq!(
        (under_the_rent, over_the_rent, second_family),
        (5, 3, 1),
        "sales in SOL that pay less than the accumulator's rent, that pay more, and the ones \
         of the second family"
    );
}

/// **A buy that pins more tokens than the curve has left.** Where the
/// program goes on past the curve, the module prices both parts and the
/// program takes what it quoted; where it does not, the module answers
/// that the curve cannot fill the amount and the program refuses the buy.
#[test]
fn a_pinned_buy_past_the_curve_takes_what_the_module_quoted() {
    let (mut filled, mut refused) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let left = state(&fresh, &*pool).real_token_reserves;
        let want = left + left / 16 + 1_000_000;
        let what = format!("{name}: {want} tokens pinned, {left} left on the curve");
        let mut bench = fresh.clone();
        match quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            want,
            Mode::ExactOut,
            Walk::WIDEST,
        ) {
            Ok(quoted) => {
                let req = request(
                    &bench,
                    &*pool,
                    &pair.quote.mint,
                    quoted.amount,
                    want,
                    Mode::ExactOut,
                );
                one_atom_short(&bench, &*pool, &req, TOO_MUCH_TAKEN)
                    .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: for {}: {why}", quoted.amount));
                holds(&bench, &case, &*pool, &req, &ran, (quoted.amount, want))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(want),
                    "{what}: the tokens pinned"
                );
                if pair.quote.native {
                    assert_eq!(
                        lamports_beyond(&bench, &*pool, &req, &ran, (quoted.amount, want)),
                        i128::from(ran.leg.payer_rent),
                        "{what}: the lamports paid against the quote"
                    );
                } else {
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.source),
                        -i128::from(quoted.amount),
                        "{what}: the quote tokens paid"
                    );
                }
                assert!(
                    state(&bench, &*pool).complete,
                    "{what}: the curve is complete"
                );
                // The fee the quote states, the curve's part and the
                // pool's, is what the program charged.
                assert_eq!(
                    charged(
                        &state(&fresh, &*pool),
                        &state(&bench, &*pool),
                        &ran,
                        pair.quote.native
                    ),
                    i128::from(quoted.fee_amount),
                    "{what}: the fee the quote states, against what the program charged"
                );
                filled += 1;
            }
            Err(Refusal::NoDepth) => {
                // Built all the same, with all the trader has allowed.
                let req = request(
                    &bench,
                    &*pool,
                    &pair.quote.mint,
                    1_000_000_000_000,
                    want,
                    Mode::ExactOut,
                );
                let sent = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                let why = sent
                    .outcome
                    .err()
                    .unwrap_or_else(|| panic!("{what}: the program filled it"));
                assert!(
                    is_the_venues(&why, &program::PROGRAM, NOT_ENOUGH_TOKENS),
                    "{what}: {why}"
                );
                println!("{what}: refused by both ({why})");
                refused += 1;
            }
            Err(other) => panic!("{what}: {other}"),
        }
    }
    assert_eq!((filled, refused), (7, 4), "filled, refused by both");
}

/// **A curve short of its rent is topped up by the trade, out of the
/// trader's lamports**: the payer's own here, where the trader pays for
/// itself. (Where another wallet pays, it pays this too, ahead of the
/// trade: `another_wallet_pays_what_the_venue_charges_too`.) The states
/// are written: a recorded curve with lamports taken out of its account,
/// a few and many. Where that leaves the account short of what it owes,
/// the leg declares what it lacks with the rest of its rent, and the
/// program takes exactly what the leg declares.
#[test]
fn a_curve_short_of_its_rent_costs_what_the_leg_declares() {
    let (mut ran_all, mut short_of_rent) = (0, 0);
    for (name, case, fresh) in trading() {
        let accumulator = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        let mut declared = Vec::new();
        for taken in [0u64, 1, 250_000, 1_400_000] {
            let what = format!("{name}: a curve with {taken} lamports taken out");
            let mut bench = fresh.clone();
            let key = open(&fresh, &case).key();
            let mut account = bench.account(&key).unwrap();
            account.lamports -= taken;
            bench.svm.set_account(key, account).unwrap();
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let spend = 20_000_000;
            let quoted = quote(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                quoted.amount,
                Mode::ExactIn,
            );
            one_atom_short(&bench, &*pool, &req, TOO_FEW_TOKENS)
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (spend, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                lamports_beyond(&bench, &*pool, &req, &ran, (spend, quoted.amount)),
                i128::from(ran.leg.payer_rent),
                "{what}: taken against declared"
            );
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted.amount),
                "{what}: the tokens received"
            );
            declared.push(ran.leg.payer_rent - accumulator);
            ran_all += 1;
        }
        // What the account lacks grows lamport for lamport once it is
        // short: the last two states are, on every curve.
        println!("{name}: short by {declared:?}");
        assert!(declared[3] > 0, "{name}: {declared:?}");
        if declared[2] > 0 {
            assert_eq!(declared[3] - declared[2], 1_150_000, "{name}: {declared:?}");
        }
        short_of_rent += declared.iter().filter(|short| **short > 0).count();
    }
    assert_eq!(
        (ran_all, short_of_rent),
        (44, 38),
        "buys, on a curve short of its rent"
    );
}

/// **A trader that pays for itself is taken what the curve's account
/// lacks, and at most the rent of the account.** The program wants the
/// account's lamports to cover the rent of the length the trade leaves
/// it at, today's 206 bytes or its own where it is longer, beside what
/// the curve owes; and it takes from the trader what the lamports beyond
/// what the curve owes lack of that rent. An account that holds less than
/// the curve owes has none of its rent: the program takes the rent whole
/// and no more, however far behind the account is, and leaves it as far
/// behind its data as it was. The leg declares that number, to the
/// lamport.
///
/// The states are written, on every curve that trades: its account at
/// the 49 bytes of the first curves, at 81, at 150, at the 166 of every
/// curve before the creation-slot tax, at today's 206, and at 240,
/// longer than any the program has made (quoted in a token, from 150:
/// shorter, the quote mint would be cut). Each short of the rent of
/// the length the trade leaves it at and of what the curve owes there by
/// a lamport, by 250,000, by that rent less a lamport, by the rent, by the
/// rent and a lamport, by a SOL where it holds one, and holding one
/// lamport.
///
/// A buy and a sale, where the curve can pay one, run at their quotes:
/// the program takes what the leg declares, which is the number counted
/// here from that rule and not taken from the module, in both families of
/// instructions; and the account is left at the length the rule says,
/// lacking what it lacked beyond what was taken. A
/// sale of an account that holds fewer lamports than the sale pays is
/// refused by the runtime, which wants the account rent-exempt after it:
/// such an account cannot pay it out, whatever a leg declares.
///
/// A curve opened from its frames does not know its account, and budgets
/// the rent of today's length whole: at today's length and shorter the
/// program takes no more, on any of these states.
///
/// The rate is the chain's `Rent` sysvar's, and the module reads the
/// same: with the chain's rate at 6,960 lamports a byte, the recorded
/// account, which holds its rent at 5,080, lacks the difference on its
/// (128 + 206) bytes, 627,920 lamports less what it holds beyond its rent
/// and what it owes, and an account holding one lamport is taken the
/// rent at that rate, 2,324,640 where the curve owes anything.
///
/// This is also why a payer is sent after a curve for that rent and no
/// more (the module's page): it is the most the program takes for an
/// account of today's length.
#[test]
fn a_trader_that_pays_for_itself_is_taken_what_a_curve_lacks_and_at_most_its_rent() {
    /// Longer than any account the program has made.
    const LONGER: usize = 240;
    let spend = 30_000_000;
    let tokens = FIRST_SALES[0];
    let second = [
        program::instruction::BUY_EXACT_QUOTE_IN_V2,
        program::instruction::SELL_V2,
    ];
    let (mut buys, mut sales, mut cannot_pay, mut cannot_pay_out) = (0, 0, 0, 0);
    let (mut past_the_rent, mut second_family, mut at_another_rate) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let opened = open(&fresh, &case);
        let (curve, pair) = (opened.key(), opened.pair());
        let recorded = state(&fresh, &*opened);
        let rent = |len| fresh.svm.minimum_balance_for_rent_exemption(len);
        let (today, accumulator) = (rent(BondingCurve::LEN), rent(ACCUMULATOR_LEN));
        // What the curve owes, as the program counts it at a length: on a
        // curve quoted in SOL its reserves, and from 141 bytes on its
        // fees.
        let owed_at = |len: usize| match (pair.quote.native, len >= 141) {
            (false, _) => 0,
            (true, false) => recorded.real_quote_reserves,
            (true, true) => {
                recorded.real_quote_reserves
                    + recorded.creator_fee.unwrap()
                    + recorded.protocol_fees.unwrap()
            }
        };
        let lengths: &[usize] = if pair.quote.native {
            &[
                BondingCurve::FIRST_LEN,
                81,
                150,
                166,
                BondingCurve::LEN,
                LONGER,
            ]
        } else {
            &[150, 166, BondingCurve::LEN, LONGER]
        };
        // What the curve's account lacks after a trade, of the rent of
        // its length and what the curve owes then.
        let lacks_after = |bench: &Bench| {
            let account = bench.account(&curve).unwrap();
            let left = BondingCurve::decode(&account.data).unwrap();
            let owed = if pair.quote.native {
                left.real_quote_reserves + left.creator_fee.unwrap() + left.protocol_fees.unwrap()
            } else {
                0
            };
            i128::from(rent(account.data.len())) + i128::from(owed) - i128::from(account.lamports)
        };
        for &len in lengths {
            let owed = owed_at(len);
            // The rent of the length the trade leaves the account at, and
            // what the account holds when it lacks nothing.
            let its_rent = rent(len.max(BondingCurve::LEN));
            let whole = its_rent + owed;
            let mut shorts = vec![
                1,
                250_000,
                its_rent - 1,
                its_rent,
                its_rent + 1,
                1_000_000_000,
                whole - 1,
            ];
            // An account holds a lamport at least.
            shorts.retain(|short| *short < whole);
            shorts.sort_unstable();
            shorts.dedup();
            for short in shorts {
                let held = whole - short;
                let mut written = fresh.clone();
                let mut account = written.account(&curve).unwrap();
                account.data.resize(len, 0);
                account.lamports = held;
                written.svm.set_account(curve, account).unwrap();
                let what = format!(
                    "{name}: the curve's account of {len} bytes, holding {held} lamports, short \
                     by {short}"
                );
                // The program's rule.
                let taken = short.min(its_rent);
                past_the_rent += usize::from(short > its_rent);
                // What a curve opened from its frames budgets.
                let framed = from_its_frames(&written, &case);
                assert_eq!(
                    framed.rent_deficit(&written.chain()),
                    Some(today),
                    "{what}: the budget of the curve opened from its frames"
                );
                assert!(len > BondingCurve::LEN || taken <= today, "{what}");

                let mut bench = written.clone();
                let (req, ran) = buy(&what, &case, &mut bench, spend);
                let pool = open(&written, &case);
                let received = u64::try_from(ran.outcome.token_delta(&ran.leg.destination));
                assert_eq!(
                    lamports_beyond(&bench, &*pool, &req, &ran, (spend, received.unwrap())),
                    i128::from(ran.leg.payer_rent),
                    "{what}: a buy, what the program took against what the leg declares"
                );
                assert_eq!(
                    ran.leg.payer_rent - accumulator,
                    taken,
                    "{what}: what the leg of a buy declares for the curve"
                );
                assert_eq!(
                    bench.account(&curve).unwrap().data.len(),
                    len.max(BondingCurve::LEN),
                    "{what}: the length after a buy"
                );
                assert_eq!(
                    lacks_after(&bench),
                    i128::from(short - taken),
                    "{what}: what the account lacks after a buy"
                );
                second_family +=
                    usize::from(second.contains(&ran.leg.swap.data[..8].try_into().unwrap()));
                buys += 1;

                let quoted = match quote(
                    &written,
                    &*pool,
                    &pair.base.mint,
                    tokens,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) {
                    Ok(quoted) => quoted,
                    Err(refusal) => {
                        assert_eq!(refusal, Refusal::NoDepth, "{what}: a sale of {tokens}");
                        cannot_pay += 1;
                        continue;
                    }
                };
                let mut bench = written.clone();
                if pair.quote.native && held < quoted.amount {
                    // Past its rent, and holding less than the sale pays.
                    assert!(short > its_rent, "{what}");
                    let req = request(
                        &bench,
                        &*pool,
                        &pair.base.mint,
                        tokens,
                        quoted.amount,
                        Mode::ExactIn,
                    );
                    let why = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                        .outcome
                        .err()
                        .unwrap_or_else(|| panic!("{what}: a sale the account cannot pay ran"));
                    assert!(
                        why.contains("InsufficientFundsForRent"),
                        "{what}: a sale the account cannot pay out: {why}"
                    );
                    cannot_pay_out += 1;
                    continue;
                }
                let (quoted, ran) = sell(&what, &case, &mut bench, tokens);
                let req = request(
                    &bench,
                    &*pool,
                    &pair.base.mint,
                    tokens,
                    quoted.amount,
                    Mode::ExactIn,
                );
                assert_eq!(
                    lamports_beyond(&bench, &*pool, &req, &ran, (tokens, quoted.amount)),
                    i128::from(ran.leg.payer_rent),
                    "{what}: a sale, what the program took against what the leg declares"
                );
                assert_eq!(
                    ran.leg.payer_rent - accumulator,
                    taken,
                    "{what}: what the leg of a sale declares for the curve"
                );
                assert_eq!(
                    lacks_after(&bench),
                    i128::from(short - taken),
                    "{what}: what the account lacks after a sale"
                );
                second_family +=
                    usize::from(second.contains(&ran.leg.swap.data[..8].try_into().unwrap()));
                sales += 1;
            }
        }

        // The chain's rate at 6,960 a byte: the rent is counted at the
        // `Rent` sysvar's rate, and so is the most the program takes.
        let real = fresh.account(&curve).unwrap().lamports;
        let owed = owed_at(BondingCurve::LEN);
        for held in [real, 1] {
            let mut dearer = fresh.clone();
            dearer
                .svm
                .set_sysvar(&solana_rent::Rent::with_lamports_per_byte(6_960));
            let rent = |len| dearer.svm.minimum_balance_for_rent_exemption(len);
            let (its_rent, accumulator) = (rent(BondingCurve::LEN), rent(ACCUMULATOR_LEN));
            assert_eq!(its_rent, 2_324_640, "{name}");
            let mut account = dearer.account(&curve).unwrap();
            account.lamports = held;
            dearer.svm.set_account(curve, account).unwrap();
            let what = format!(
                "{name}: the chain's rate at 6,960 a byte, the curve's account holding {held} \
                 lamports"
            );
            let taken = (its_rent + owed).saturating_sub(held).min(its_rent);
            if held == real {
                // An account of 166 bytes holds less than today's rent at
                // the chain's rate: the forty bytes it grows by.
                assert_eq!(
                    i128::from(taken) + i128::from(real) - i128::from(today) - i128::from(owed),
                    627_920,
                    "{what}"
                );
            }
            let pool = open(&dearer, &case);
            let (req, ran) = buy(&what, &case, &mut dearer, spend);
            let received = u64::try_from(ran.outcome.token_delta(&ran.leg.destination));
            assert_eq!(
                lamports_beyond(&dearer, &*pool, &req, &ran, (spend, received.unwrap())),
                i128::from(ran.leg.payer_rent),
                "{what}: what the program took against what the leg declares"
            );
            assert_eq!(
                ran.leg.payer_rent - accumulator,
                taken,
                "{what}: what the leg declares for the curve"
            );
            at_another_rate += 1;
        }
    }
    println!(
        "{buys} buys and {sales} sales the trader paid for on a curve's account short of its \
         rent, {past_the_rent} accounts short by more than the rent; {cannot_pay} sales a \
         curve cannot pay, {cannot_pay_out} an account behind its data cannot pay out; \
         {second_family} trades of the second family; {at_another_rate} buys at another rate"
    );
    assert_eq!(
        (buys, sales, cannot_pay, cannot_pay_out),
        (294, 192, 72, 30),
        "buys, sales, sales a curve cannot pay, sales an account behind its data cannot pay out"
    );
    assert_eq!(
        (past_the_rent, second_family, at_another_rate),
        (78, 44, 22),
        "accounts short by more than the rent, trades of the second family, buys at another \
         rate"
    );
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program takes, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut cannot_pay) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 10_000_000u64, 3_333_333u64),
            (pair.quote.mint, 1_000_000, 4_000_000),
            (pair.base.mint, 1_000_000_000, 400_000_000),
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
                cannot_pay += 1;
                continue;
            };
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, written)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let amounts = (written, other.amount);
            holds(&bench, &case, &*pool, &req, &ran, amounts)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            if input == pair.base.mint {
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.source),
                    -i128::from(written)
                );
            } else {
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(other.amount),
                    "{what}: received against the quote of what was written"
                );
            }
            // Where a side is SOL, the lamports say the same: what was
            // written was taken, and the quote of it paid.
            if pair.quote.native {
                assert_eq!(
                    lamports_beyond(&bench, &*pool, &req, &ran, amounts),
                    i128::from(ran.leg.payer_rent),
                    "{what}: the lamports"
                );
            } else if input == pair.base.mint {
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(other.amount),
                    "{what}: the quote tokens received"
                );
            }
            ran_all += 1;
        }
    }
    assert_eq!(
        (ran_all, cannot_pay),
        (29, 4),
        "legs run with another input, refused"
    );
}

/// **A curve with no creator is charged no creator fee.** A curve made
/// before curves had creators names none, and so does one whose creator
/// was never set: the module charges such a curve no creator's share. The
/// states are written: every recorded curve that trades, its creator
/// written to the zero key. On the coins that trade with the first family
/// of instructions, buys of the ladder and the sale of half of each pay
/// what the module quoted, to the atom, and the fee the quote states is
/// what the curve's reserve did not get: less than the same curve's fee
/// with its creator. The program counted no creator's fee on the curve,
/// where on the curve as recorded it counts one. A coin that pays
/// cashback trades with the second family, which names its creator's
/// vault: with no creator the module builds no leg.
#[test]
fn a_curve_with_no_creator_is_charged_no_creator_fee() {
    let (mut buys, mut sales, mut no_leg) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let curve = open(&fresh, &case).key();
        let mut bench = fresh.clone();
        let mut account = bench.account(&curve).unwrap();
        account.data[49..81].fill(0);
        bench.svm.set_account(curve, account).unwrap();
        let pool = open(&bench, &case);
        let pair = pool.pair();
        let written = state(&bench, &*pool);
        assert_eq!(written.creator, Some(Address::default()), "{name}");
        if written.is_cashback_coin == Some(true) {
            let spend = 30_000_000;
            let quoted = quote(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                quoted.amount,
                Mode::ExactIn,
            );
            assert!(
                matches!(
                    pool.leg(&req, &bench.chain(), &bench.clock()),
                    Err(Decline::Layout(_))
                ),
                "{name}: a leg"
            );
            no_leg += 1;
            continue;
        }
        // On the curve as recorded the program counts a creator's fee.
        let mut recorded_curve = fresh.clone();
        let counted = |bench: &Bench| state(bench, &*pool).creator_fee.unwrap();
        let before = counted(&recorded_curve);
        buy(&name, &case, &mut recorded_curve, 30_000_000);
        assert!(
            counted(&recorded_curve) > before,
            "{name}: the creator's fee the program counts on the curve as recorded"
        );
        for spend in [1_000_000u64, 30_000_000, 1_000_000_000] {
            let what = format!("{name}: a buy of {spend}, no creator");
            let with_creator = quote(
                &fresh,
                &*open(&fresh, &case),
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let quoted = quote(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            assert!(
                quoted.fee_amount < with_creator.fee_amount,
                "{what}: a fee of {} against {} with the creator",
                quoted.fee_amount,
                with_creator.fee_amount
            );
            let mut traded = bench.clone();
            let (_, ran) = buy(&name, &case, &mut traded, spend);
            assert_eq!(
                counted(&traded),
                counted(&bench),
                "{what}: the creator's fee the program counted"
            );
            buys += 1;
            let held = ran.outcome.token_delta(&ran.leg.destination) as u64;
            sell(&name, &case, &mut traded, held / 2);
            assert_eq!(
                counted(&traded),
                counted(&bench),
                "{what}, then a sale: the creator's fee the program counted"
            );
            sales += 1;
        }
    }
    assert_eq!(
        (buys, sales, no_leg),
        (30, 30, 1),
        "buys and sales on a curve with no creator, coins with no leg"
    );
}

/// **A buy of no tokens is refused by both.** The module quotes no pinned
/// buy of zero tokens (`zero amount`), and no spend too small to buy a
/// token (`no depth`). The program refuses the pinned buy of zero tokens
/// the module builds all the same (`BuyZeroAmount`), and a spend that buys
/// no token at the one atom a leg asks at least, with its own errors: a
/// spend of one atom does not cover its fees, each share rounded up on its
/// own (`BuyNotEnoughSolToCoverFees`), and what the fees leave of the next
/// ones buys no token (`BuySlippageBelowMinTokensOut`). The first spend
/// the module quotes, the program pays, to the atom. On every curve that
/// trades, in both families of instructions.
#[test]
fn a_buy_of_no_tokens_is_refused_by_both() {
    let (mut zero, mut under_its_fees, mut no_token, mut first) = (0, 0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let what = format!("{name}: no tokens, pinned");
        match quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            0,
            Mode::ExactOut,
            Walk::WIDEST,
        ) {
            Err(Refusal::Degenerate(_)) => {}
            other => panic!("{what}: {other:?}"),
        }
        let mut bench = fresh.clone();
        let req = request(
            &bench,
            &*pool,
            &pair.quote.mint,
            1_000_000,
            0,
            Mode::ExactOut,
        );
        let sent =
            swap(&mut bench, &*pool, &req).unwrap_or_else(|decline| panic!("{what}: {decline}"));
        assert_eq!(sent.leg.swap.data[8..16], 0u64.to_le_bytes(), "{what}");
        let why = sent
            .outcome
            .err()
            .unwrap_or_else(|| panic!("{what}: the program ran it"));
        assert!(
            is_the_venues(&why, &program::PROGRAM, BUY_ZERO_AMOUNT),
            "{what}: {why}"
        );
        zero += 1;
        for spend in 1u64..=100 {
            let what = format!("{name}: a buy of {spend}");
            match quote(
                &fresh,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            ) {
                Err(Refusal::NoDepth) => {
                    let mut bench = fresh.clone();
                    let req = request(&bench, &*pool, &pair.quote.mint, spend, 1, Mode::ExactIn);
                    let why = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                        .outcome
                        .err()
                        .unwrap_or_else(|| panic!("{what}: the program ran it"));
                    if is_the_venues(&why, &program::PROGRAM, SPEND_UNDER_ITS_FEES) {
                        under_its_fees += 1;
                    } else {
                        assert!(
                            is_the_venues(&why, &program::PROGRAM, TOO_FEW_TOKENS),
                            "{what}: {why}"
                        );
                        no_token += 1;
                    }
                }
                Ok(_) => {
                    buy(&name, &case, &mut fresh.clone(), spend);
                    first += 1;
                    break;
                }
                Err(other) => panic!("{what}: {other}"),
            }
        }
    }
    assert_eq!(
        (zero, under_its_fees, no_token, first),
        (11, 11, 22, 11),
        "pinned buys of no tokens, spends under their fees, spends that buy no token, first \
         spends quoted"
    );
}

/// **A buy is 24 bytes, and the program reads it as one whose third
/// argument is false.** The program's buys take a third argument, a flag
/// that lets a buy past the curve's last token stop there; every buy the
/// module builds leaves it off. On every curve that trades, a buy past
/// the curve's last token, built for one token at least, is sent as built
/// and with the flag written: as 0 the program does what it does with the
/// 24 bytes. As 1, on a coin whose buy goes on to the pool after the
/// curve it does the same, and where the 24 bytes are refused (a mayhem
/// coin, a coin that pays cashback) it stops at the curve's last tokens,
/// completes the curve, and takes less than the spend: what the module
/// quotes for a pinned buy of those tokens, which the program takes from
/// the same state as quoted. Any other byte it cannot read
/// (`InstructionDidNotDeserialize`). Every run that pays the whole spend
/// is held as every swap is.
#[test]
fn a_buy_is_read_as_one_whose_third_argument_is_false() {
    let (mut went_on, mut stopped, mut unread) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let left = state(&fresh, &*pool).real_token_reserves;
        let spend = if pair.quote.native {
            200_000_000_000
        } else {
            200_000_000_000_000
        };
        let what = format!("{name}: a buy of {spend} past the curve's last {left} tokens");
        let quoted = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        );
        let req = request(&fresh, &*pool, &pair.quote.mint, spend, 1, Mode::ExactIn);
        let leg = pool
            .leg(&req, &fresh.chain(), &fresh.clock())
            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
        assert_eq!(leg.swap.data.len(), 24, "{what}: the bytes of the buy");
        // A run that pays the whole spend is held as every swap is, to
        // what it delivered. The one that stops at the curve's last token
        // takes less than the spend, and is held below to the module's
        // pinned buy of those tokens. Each answers what it delivered and
        // what left the trader: its lamports on a curve quoted in SOL, its
        // account of the quote on one quoted in a token.
        let goes_on = quoted.is_ok();
        let trader = fresh.trader;
        let paid = |outcome: &dad_conformance::bench::Outcome, leg: &Leg| {
            if pair.quote.native {
                -outcome.lamport_delta(&trader)
            } else {
                -outcome.token_delta(&leg.source)
            }
        };
        let sent = |flag: Option<u8>| {
            let mut bench = fresh.clone();
            if !pair.quote.native {
                let trader = bench.trader;
                bench
                    .fund(&trader, &pair.quote.mint, &pair.quote.token_program, spend)
                    .unwrap();
            }
            let mut leg = leg.clone();
            leg.swap.data.extend(flag);
            let creations = creations(&bench, &leg);
            bench.run(&leg).map(|outcome| {
                let ran = Ran {
                    leg: leg.clone(),
                    outcome,
                    creations,
                };
                let received = ran.outcome.token_delta(&leg.destination);
                if goes_on || flag != Some(1) {
                    holds(&bench, &case, &*pool, &req, &ran, (spend, received as u64))
                        .unwrap_or_else(|why| panic!("{what}: the flag {flag:?}: {why}"));
                } else {
                    assert!(
                        state(&bench, &*pool).complete,
                        "{what}: the curve is complete"
                    );
                }
                (received, paid(&ran.outcome, &leg))
            })
        };
        let as_built = sent(None);
        assert_eq!(sent(Some(0)), as_built, "{what}: the flag written as 0");
        match quoted {
            Ok(quoted) => {
                assert!(quoted.amount > left, "{what}");
                assert_eq!(
                    as_built.as_ref().map(|(received, _)| *received),
                    Ok(i128::from(quoted.amount)),
                    "{what}"
                );
                assert_eq!(sent(Some(1)), as_built, "{what}: the flag written as 1");
                went_on += 1;
            }
            Err(Refusal::NoDepth) => {
                let why = as_built.expect_err(&what);
                assert!(
                    is_the_venues(&why, &program::PROGRAM, NOT_ENOUGH_TOKENS),
                    "{what}: {why}"
                );
                let (received, stopped_paid) =
                    sent(Some(1)).unwrap_or_else(|why| panic!("{what}: the flag 1: {why}"));
                assert_eq!(received, i128::from(left), "{what}: the flag written as 1");
                // What it took is what the module prices a pinned buy of
                // the curve's last tokens at, which the program takes as
                // quoted: both trades pay the same rents beside.
                let pinned = quote(
                    &fresh,
                    &*pool,
                    &pair.quote.mint,
                    left,
                    Mode::ExactOut,
                    Walk::WIDEST,
                )
                .unwrap_or_else(|refusal| panic!("{what}: its last tokens: {refusal}"));
                assert!(pinned.amount < spend, "{what}: less than the spend");
                let mut alone = fresh.clone();
                let pinned_req = request(
                    &alone,
                    &*pool,
                    &pair.quote.mint,
                    pinned.amount,
                    left,
                    Mode::ExactOut,
                );
                let ran = swap(&mut alone, &*pool, &pinned_req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: its last tokens, pinned: {why}"));
                holds(
                    &alone,
                    &case,
                    &*pool,
                    &pinned_req,
                    &ran,
                    (pinned.amount, left),
                )
                .unwrap_or_else(|why| panic!("{what}: its last tokens, pinned: {why}"));
                if pair.quote.native {
                    assert_eq!(
                        lamports_beyond(&alone, &*pool, &pinned_req, &ran, (pinned.amount, left)),
                        i128::from(ran.leg.payer_rent),
                        "{what}: its last tokens, pinned: the lamports against the quote"
                    );
                } else {
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.source),
                        -i128::from(pinned.amount),
                        "{what}: its last tokens, pinned: the quote paid"
                    );
                }
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(left),
                    "{what}: its last tokens, pinned"
                );
                assert_eq!(
                    stopped_paid,
                    paid(&ran.outcome, &ran.leg),
                    "{what}: what the flag's stop took, against the pinned buy of the same tokens"
                );
                stopped += 1;
            }
            Err(other) => panic!("{what}: {other}"),
        }
        let why = sent(Some(2)).expect_err(&what);
        assert!(
            is_the_venues(&why, &program::PROGRAM, UNREADABLE),
            "{what}: {why}"
        );
        unread += 1;
    }
    assert_eq!(
        (went_on, stopped, unread),
        (7, 4, 11),
        "buys that go on past the curve, buys the flag stops at its last token, flags not read"
    );
}

/// An account of another recorded case, written into `bench` where it is
/// not there: what the case has of an account the bench's own case does
/// not hold.
fn written_from(bench: &mut Bench, case: &str, key: &Address) {
    if bench.account(key).is_some() {
        return;
    }
    let (_, other, _) = recorded(case)
        .into_iter()
        .find(|(name, _, _)| name == case)
        .unwrap_or_else(|| panic!("no case {case}"));
    let account = &other.accounts[key];
    bench
        .svm
        .set_account(
            *key,
            solana_account::Account {
                lamports: account.lamports,
                data: account.data.clone(),
                owner: account.owner,
                executable: false,
                rent_epoch: u64::MAX,
            },
        )
        .unwrap();
}

/// **Coins that pay cashback on the curves no case has**, written. No
/// recorded curve pays cashback but one, quoted in SOL and not a mayhem
/// coin, and no curve read from mainnet at about slot 469,588,000 pays it
/// at all. So the flag is written: on the recorded coin that pays
/// cashback, the mayhem flag too; the cashback flag on two of the three
/// curves quoted in a token, each at a creator rate of its own (the one
/// that holds nine atoms of its quote is left out), and on the mayhem
/// coin quoted in USDC, which then is both at once. A
/// coin that pays cashback trades with the second family of
/// instructions, which names accounts the other cases do not hold: the
/// program's global volume accumulator and its fee recipient are written
/// as the recorded coin that pays cashback has them, and its reserved fee
/// recipient, which a mayhem coin pays, with its token account of wrapped
/// SOL, as the recorded PumpSwap pool of a mayhem coin that pays cashback
/// has them.
fn paying_cashback() -> Vec<(String, Case, Bench)> {
    let mut states = Vec::new();
    for (name, case, fresh) in trading() {
        let (mayhem, cashback) = match name.as_str() {
            "pumpfun-cashback" => (true, true),
            "pumpfun-token-quote" | "pumpfun-token-quote-own-rate" | "pumpfun-usdc-mayhem" => {
                (false, true)
            }
            _ => continue,
        };
        let mut bench = fresh.clone();
        let curve = open(&fresh, &case).key();
        let mut account = bench.account(&curve).unwrap();
        account.data[81] |= u8::from(mayhem);
        account.data[82] |= u8::from(cashback);
        bench.svm.set_account(curve, account).unwrap();
        let global = Global::decode(&fresh.account(&program::GLOBAL).unwrap().data).unwrap();
        let reserved = global.reserved_fee_recipient.unwrap();
        let reserved_wrapped_sol =
            dad_token::pda::ata(&reserved, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap();
        written_from(
            &mut bench,
            "pumpfun-cashback",
            &program::GLOBAL_VOLUME_ACCUMULATOR,
        );
        written_from(
            &mut bench,
            "pumpfun-cashback",
            &global.fee_recipient.unwrap(),
        );
        written_from(&mut bench, "pumpswap-cashback-mayhem-short", &reserved);
        written_from(
            &mut bench,
            "pumpswap-cashback-mayhem-short",
            &reserved_wrapped_sol,
        );
        let written = state(&bench, &*open(&bench, &case));
        assert_eq!(written.is_cashback_coin, Some(true), "{name}");
        states.push((format!("{name}, paying cashback"), case, bench));
    }
    assert_eq!(states.len(), 4, "the written coins that pay cashback");
    states
}

/// **A coin that pays cashback on a mayhem curve, or on a curve quoted in a
/// token, trades with the second family as the module quotes it**, on the
/// written states of [`paying_cashback`]: a mayhem coin quoted in SOL, two
/// curves quoted in a token, each at a creator rate of its own, and a
/// mayhem coin quoted in USDC. Buys of the ladder pay what the
/// module quoted, to the atom, and the sale of a part of each; a pinned
/// buy takes what it quoted. The protocol's fee of a mayhem coin goes to
/// the reserved fee recipient, in SOL or in its token account of the
/// quote, and the trade names no other; on the others to the fee
/// recipient. Each trade is the second family's. Another wallet pays a
/// buy and a first sale ([`another_wallet_pays`]): the payer creates
/// every account the trade needs, and the trader gives and receives the
/// swap's amounts and nothing else.
#[test]
fn a_coin_that_pays_cashback_trades_on_a_mayhem_curve_and_on_one_quoted_in_a_token() {
    let (mut buys, mut sales, mut pinned, mut sponsored) = (0, 0, 0, 0);
    let mut cannot_pay = 0;
    // The most the seven creations beside a sale burnt together.
    let mut beside_most = 0;
    let second_family = [
        program::instruction::BUY_EXACT_QUOTE_IN_V2,
        program::instruction::BUY_V2,
        program::instruction::SELL_V2,
    ];
    for (name, case, fresh) in paying_cashback() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let curve = state(&fresh, &*pool);
        let global = Global::decode(&fresh.account(&program::GLOBAL).unwrap().data).unwrap();
        let (paid, not_named) = if curve.is_mayhem_mode == Some(true) {
            (global.reserved_fee_recipient, global.fee_recipient)
        } else {
            (global.fee_recipient, global.reserved_fee_recipient)
        };
        let (paid, not_named) = (paid.unwrap(), not_named.unwrap());
        let paid_in_quote = if pair.quote.native {
            paid
        } else {
            dad_token::pda::ata(&paid, &pair.quote.token_program, &pair.quote.mint).unwrap()
        };
        let fee_received = |ran: &Ran| {
            if pair.quote.native {
                ran.outcome.lamport_delta(&paid_in_quote)
            } else {
                ran.outcome.token_delta(&paid_in_quote)
            }
        };
        for spend in SPENDS {
            let what = format!("{name}: a buy of {spend}");
            let mut bench = fresh.clone();
            let (_, ran) = buy(&name, &case, &mut bench, spend);
            assert!(
                second_family.contains(&ran.leg.swap.data[..8].try_into().unwrap()),
                "{what}: the second family"
            );
            let named = names(&ran.leg);
            assert!(
                named.contains(&paid) && !named.contains(&not_named),
                "{what}: the fee recipients named"
            );
            assert!(
                fee_received(&ran) > 0,
                "{what}: the protocol's fee received"
            );
            buys += 1;
            let held = ran.outcome.token_delta(&ran.leg.destination) as u64;
            // Quoted in a token, the trade names seven token accounts, all
            // there by now, and the sale is sent beside the creation of
            // each as every swap is: `dad-tx` counts the seven, which
            // together burn more than the fifth it adds to the leg's
            // number.
            let (_, sold) = sell(&name, &case, &mut bench, held / 3);
            if !pair.quote.native {
                assert_eq!((sold.creations.len(), sold.created()), (7, 0), "{what}");
                let beside: u64 = sold.creation_units().unwrap().iter().sum();
                assert!(
                    beside > u64::from(sold.leg.compute_units) / 5,
                    "{what}: the seven creations burnt {beside}"
                );
                beside_most = beside_most.max(beside);
            }
            assert!(
                second_family.contains(&sold.leg.swap.data[..8].try_into().unwrap()),
                "{what}, then a sale: the second family"
            );
            assert!(
                fee_received(&sold) > 0,
                "{what}, then a sale: the protocol's fee received"
            );
            sales += 1;
        }
        // A pinned buy.
        let what = format!("{name}: a pinned buy");
        let reference = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            10_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let want = reference.amount / 2;
        let quoted = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            want,
            Mode::ExactOut,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let mut bench = fresh.clone();
        let req = request(
            &bench,
            &*pool,
            &pair.quote.mint,
            quoted.amount,
            want,
            Mode::ExactOut,
        );
        one_atom_short(&bench, &*pool, &req, TOO_MUCH_TAKEN)
            .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        holds(&bench, &case, &*pool, &req, &ran, (quoted.amount, want))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            ran.leg.swap.data[..8],
            program::instruction::BUY_V2,
            "{what}"
        );
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(want),
            "{what}: the tokens pinned"
        );
        pinned += 1;
        // Another wallet pays.
        for (buy, amount) in [(true, 30_000_000u64), (false, FIRST_SALES[0])] {
            let side = if buy { pair.quote } else { pair.base };
            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let what = format!("{name}: {amount} of {}, another wallet paying", side.mint);
            let pool = open(&bench, &case);
            let Ok(quoted) = quote(
                &bench,
                &*pool,
                &side.mint,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            ) else {
                // The curve does not hold what the sale would take of its
                // quote.
                assert!(!buy, "{what}");
                cannot_pay += 1;
                continue;
            };
            let paid = another_wallet_pays(
                &what,
                &case,
                &mut bench,
                &*pool,
                Accumulator::NotHeldAndAbsent,
                &side.mint,
                (amount, quoted.amount),
            );
            assert!(paid.second_family, "{what}");
            sponsored += 1;
        }
    }
    // Every trade is held to no more than its leg declares (`holds`).
    println!("{buys} buys and {sales} sales");
    assert_eq!(
        (buys, sales, pinned, sponsored, cannot_pay),
        (20, 20, 4, 7, 1),
        "buys, sales, pinned buys, trades another wallet paid for, sales a curve cannot pay"
    );
    println!("the seven creations beside a sale burnt {beside_most} at the most");
    assert_eq!(
        beside_most, 39_989,
        "the most the seven creations beside a sale burnt together"
    );
}

/// **Which token accounts of the quote a trade of the second family
/// creates by itself**, on the written coins quoted in a token that pay
/// cashback ([`paying_cashback`]). A leg names, to be created first, the
/// trader's account of the coin and six of the quote: the fee
/// recipient's, the buyback recipient's, the curve's, the trader's, the
/// creator's vault's and the trader's volume accumulator's. Each is left
/// out in turn, taken off the chain where it was there, the others made,
/// and the leg sent with nothing beside it: the program creates the fee
/// recipient's, the buyback recipient's, the creator's vault's and the
/// accumulator's by itself, the trader paying its rent to the lamport
/// beyond what the same leg costs it with every account there, and it
/// refuses the trade without the trader's account of the coin. The curve's and the
/// trader's own account of the quote hold the curve's reserve and the
/// spend: they are not left out.
#[test]
fn a_trade_of_the_second_family_creates_some_token_accounts_by_itself() {
    let mut seen = Vec::new();
    let mut by_itself_burnt = Vec::new();
    let mut with_every_burnt = Vec::new();
    for (name, case, fresh) in paying_cashback() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        if pair.quote.native {
            continue;
        }
        let spend = 30_000_000;
        let quoted = quote(
            &fresh,
            &*pool,
            &pair.quote.mint,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        let req = request(
            &fresh,
            &*pool,
            &pair.quote.mint,
            spend,
            quoted.amount,
            Mode::ExactIn,
        );
        let leg = pool
            .leg(&req, &fresh.chain(), &fresh.clock())
            .unwrap_or_else(|decline| panic!("{name}: {decline}"));
        let curve = pool.key();
        let trader = fresh.trader;
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        let global = Global::decode(&fresh.account(&program::GLOBAL).unwrap().data).unwrap();
        // The leg alone: what the trader's lamports went down by, and
        // what the transaction burnt as a caller sends it. It carries no
        // creation: the accounts the program creates are ones the
        // transaction created, which the payer pays for, and what
        // creating them burns is the program's own, inside the trade.
        let alone = |bench: &mut Bench| {
            bench.run_alone(&leg).map(|outcome| {
                let ran = Ran {
                    leg: leg.clone(),
                    outcome,
                    creations: Vec::new(),
                };
                moves_what_the_leg_says(bench, &case, &*pool, &req, &ran, (spend, quoted.amount))
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
                assert_eq!(
                    ran.outcome.token_delta(&leg.destination),
                    i128::from(quoted.amount),
                    "{name}: received"
                );
                let within_its_limit = burns_what_is_declared(&*pool, &req, &ran);
                (
                    ran.outcome.lamport_delta(&trader),
                    ran.outcome.compute_units + 300,
                    within_its_limit,
                )
            })
        };
        // Every token account there before it: held as every swap is.
        let mut every = fresh.clone();
        every
            .fund(&trader, &pair.quote.mint, &pair.quote.token_program, spend)
            .unwrap();
        every.create_token_accounts(&leg).unwrap();
        let (with_every, burnt_with_every, within_its_limit) =
            alone(&mut every).unwrap_or_else(|why| panic!("{name}: {why}"));
        within_its_limit.unwrap_or_else(|why| panic!("{name}: {why}"));
        let limit = u64::from(leg.compute_units) * 6 / 5;
        with_every_burnt.push((burnt_with_every, limit));
        let mut created_by_itself = Vec::new();
        for (at, account) in leg.token_accounts.iter().enumerate() {
            let whose = if account.owner == trader {
                if account.mint == pair.base.mint {
                    "the trader's, of the coin"
                } else {
                    continue;
                }
            } else if account.owner == curve {
                continue;
            } else if Some(account.owner) == global.fee_recipient
                || Some(account.owner) == global.reserved_fee_recipient
            {
                "the fee recipient's"
            } else if global.buyback_fee_recipients.contains(&account.owner) {
                "the buyback recipient's"
            } else if account.owner == accumulator {
                "the accumulator's"
            } else {
                "the creator's vault's"
            };
            let what = format!("{name}: {whose} left out");
            let mut bench = fresh.clone();
            bench
                .fund(&trader, &pair.quote.mint, &pair.quote.token_program, spend)
                .unwrap();
            let mut others = leg.clone();
            others.token_accounts.remove(at);
            bench
                .create_token_accounts(&others)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            if bench.account(&account.address).is_some() {
                bench
                    .svm
                    .set_account(account.address, Default::default())
                    .unwrap();
            }
            match alone(&mut bench) {
                Ok((lamports, burnt, within_its_limit)) => {
                    let made = bench
                        .account(&account.address)
                        .unwrap_or_else(|| panic!("{what}: the program ran and made no account"));
                    assert_eq!(made.owner, pair.quote.token_program, "{what}");
                    // Out of the trader's lamports: its rent, to the
                    // lamport.
                    let rent = bench
                        .svm
                        .minimum_balance_for_rent_exemption(made.data.len());
                    assert_eq!(
                        with_every - lamports,
                        i128::from(rent),
                        "{what}: what the trader paid for the account"
                    );
                    // Out of the transaction's compute: what creating the
                    // account inside the trade burns, which no number of
                    // the leg's declares. The leg names the account to be
                    // created first, and a caller that sends it without
                    // that creation is not held to the limit of the leg
                    // alone: it is counted where it is past it.
                    let more = burnt - burnt_with_every;
                    assert_eq!(within_its_limit.is_err(), burnt > limit, "{what}");
                    by_itself_burnt.push((whose, more, burnt > limit));
                    created_by_itself.push(whose);
                }
                Err(why) => {
                    assert_eq!(whose, "the trader's, of the coin", "{what}: {why}");
                    assert!(is_an_error_of(&why, &program::PROGRAM), "{what}: {why}");
                }
            }
        }
        println!("{name}: the program creates by itself {created_by_itself:?}");
        seen.push(created_by_itself);
    }
    let by_itself = vec![
        "the fee recipient's",
        "the buyback recipient's",
        "the creator's vault's",
        "the accumulator's",
    ];
    assert_eq!(
        seen,
        vec![by_itself; 3],
        "the accounts the program creates by itself"
    );
    // What creating each inside the trade burnt more than the same trade
    // with every account there, and whether the transaction, which
    // carries no creation, is then past the limit of its leg alone.
    println!("created inside the trade: {by_itself_burnt:#?}");
    // None of the twelve is on the cases of today's build; it can be, as
    // it was on the build before: the closest, on the first coin, whose
    // trade with every account there burns 144,825 of the 175,976 its
    // leg alone is given, and with the buyback recipient's account
    // created inside it 173,290, 2,686 under that limit. The leg names
    // these accounts to be created first, and a caller that sends their
    // creations has each counted by `dad-tx`.
    assert_eq!(
        with_every_burnt,
        [(142_914, 173_804), (142_930, 173_678), (128_128, 155_623)],
        "what the trade burnt with every account there, and the limit of its leg alone"
    );
    assert_eq!(
        by_itself_burnt,
        [
            ("the fee recipient's", 22_465, false),
            ("the buyback recipient's", 28_465, false),
            ("the creator's vault's", 25_465, false),
            ("the accumulator's", 25_465, false),
            ("the fee recipient's", 23_097, false),
            ("the buyback recipient's", 26_097, false),
            ("the creator's vault's", 26_097, false),
            ("the accumulator's", 26_097, false),
            ("the fee recipient's", 17_841, false),
            ("the buyback recipient's", 20_841, false),
            ("the creator's vault's", 20_850, false),
            ("the accumulator's", 20_841, false),
        ],
        "what the program's own creations burnt, and whether past the limit of the leg alone"
    );
}

/// **The programs of the cases are the builds the module says it was
/// proved against, and the module names no other but the ones they ran
/// before they were recorded again**; and their images on
/// chain are as long as the module and `dad-tx` declare them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    // The builds the cases ran, of the venue's own programs.
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in recorded(CASES) {
        // A build deployed after the accounts were read is not the one
        // the chain ran on them.
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
        }
        for program in std::iter::once(info.program).chain(info.also_loads.iter().map(|p| p.0)) {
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
    assert_eq!(images, 60, "images held to the chain's");
    // And the other way: a build the module says it was proved against is
    // one a case ran, or one the cases ran before they were recorded again
    // on today's builds, which stays named (docs/upgrade.md): its proofs
    // ran then. A list longer than that says more than was proved.
    let earlier = [
        dad_venue::ProgramBuild::new(
            program::PROGRAM,
            "0630a8108569c1c7a5b833c6e11276ebac03c801c495b1685fcfac99bf865cc5",
            469_055_660,
        ),
        dad_venue::ProgramBuild::new(
            program::FEE_PROGRAM,
            "5b6ceda57863f0dcc3e0e3623052f8342c2c81883379699e71d7ed5383cb3dcf",
            456_132_171,
        ),
        dad_venue::ProgramBuild::new(
            program::PROGRAM,
            "0d3baab02d7549b747b3901281d0d33042dd3a0f0478ca08047a935dec8c4edc",
            474_715_515,
        ),
    ];
    for build in info.proved {
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot))
                || earlier.contains(build),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
    assert!(earlier.iter().all(|build| info.proved.contains(build)));
    assert_eq!(
        (info.proved.len(), cases_ran.len()),
        (5, 2),
        "builds the module names, builds the cases ran"
    );
}

// --- what a leg declares, part by part -------------------------------------

/// The curve of `mint`, opened from the bench as it is now: a curve the
/// proof moved to another coin is not its case's.
fn open_mint(bench: &Bench, mint: &Address) -> Arc<dyn Pool> {
    let found = MODULE.derive(mint);
    MODULE
        .open(&found[0], &bench.chain())
        .unwrap_or_else(|refusal| panic!("{mint}: {refusal}"))
}

/// splitmix64: reproducible addresses with no dependency.
fn an_address(state: &mut u64) -> Address {
    let mut bytes = [0u8; 32];
    for word in bytes.chunks_mut(8) {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        word.copy_from_slice(&(z ^ (z >> 31)).to_le_bytes());
    }
    Address::new_from_array(bytes)
}

/// An address nobody has that `wanted` takes: addresses are tried until
/// one is.
fn found(state: &mut u64, wanted: impl Fn(&Address) -> bool) -> Address {
    loop {
        let address = an_address(state);
        if wanted(&address) {
            return address;
        }
    }
}

/// How many addresses a program tries on its way to the one `seeds` give
/// under `program`: the bumps from 255 down to the address's own.
fn tries(seeds: &[&[u8]], program: &Address) -> u32 {
    256 - u32::from(dad_token::pda::find(seeds, program).unwrap().1)
}

/// The tries of `owner`'s token account of `side`.
fn account_tries(owner: &Address, side: &Side) -> u32 {
    tries(
        &[
            owner.as_ref(),
            side.token_program.as_ref(),
            side.mint.as_ref(),
        ],
        &ASSOCIATED_TOKEN_PROGRAM,
    )
}

/// A wallet with lamports and nothing else at `address`.
fn a_wallet_at(bench: &mut Bench, address: Address, lamports: u64) {
    let wallet = solana_account::Account {
        lamports,
        data: Vec::new(),
        owner: SYSTEM_PROGRAM,
        executable: false,
        rent_epoch: u64::MAX,
    };
    bench.svm.set_account(address, wallet).unwrap();
}

/// Writes `bytes` into the account at `key`, from `at`.
fn write(bench: &mut Bench, key: &Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
}

/// **The recorded curve `name`, written as a coin that pays cashback or
/// not and as a mayhem coin or not**, with what a coin that pays cashback
/// needs and the case may not hold, as [`paying_cashback`] writes it: the
/// case, the bench, the curve's mint and the curve.
fn flagged(name: &str, cashback: bool, mayhem: bool) -> (Case, Bench, Address, Address) {
    let (_, case, mut bench) = recorded(name)
        .into_iter()
        .find(|(n, _, _)| n == name)
        .unwrap_or_else(|| panic!("no case {name}"));
    let (curve, mint) = curve_of(&case);
    write(
        &mut bench,
        &curve,
        81,
        &[u8::from(mayhem), u8::from(cashback)],
    );
    let global = Global::decode(&bench.account(&program::GLOBAL).unwrap().data).unwrap();
    let reserved = global.reserved_fee_recipient.unwrap();
    let reserved_wrapped_sol =
        dad_token::pda::ata(&reserved, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap();
    written_from(
        &mut bench,
        "pumpfun-cashback",
        &program::GLOBAL_VOLUME_ACCUMULATOR,
    );
    written_from(
        &mut bench,
        "pumpfun-cashback",
        &global.fee_recipient.unwrap(),
    );
    written_from(&mut bench, "pumpswap-cashback-mayhem-short", &reserved);
    written_from(
        &mut bench,
        "pumpswap-cashback-mayhem-short",
        &reserved_wrapped_sol,
    );
    (case, bench, mint, curve)
}

/// Replaces every 32 bytes of `data` that are a key of `map` by its value.
fn rewrite(data: &mut [u8], map: &[(Address, Address)]) {
    for (from, to) in map {
        let (from, to) = (from.to_bytes(), to.to_bytes());
        let mut at = 0;
        while at + 32 <= data.len() {
            if data[at..at + 32] == from {
                data[at..at + 32].copy_from_slice(&to);
                at += 32;
            } else {
                at += 1;
            }
        }
    }
}

/// **The curve of `mint` moved to the curve of `to`**: the mint, the
/// curve, its two token accounts and the coin's sharing config, each
/// rewritten to name the new mint and curve. A state the proof makes, to
/// move the addresses a trade derives from the mint. The new curve.
fn moved_to(bench: &mut Bench, mint: &Address, base: &Side, quote: &Side, to: &Address) -> Address {
    let curve = program::bonding_curve(mint).unwrap();
    let new_curve = program::bonding_curve(to).unwrap();
    let keys = [(*mint, *to), (curve, new_curve)];
    let ata = |owner: &Address, side: &Side| {
        dad_token::pda::ata(owner, &side.token_program, &side.mint).unwrap()
    };
    let moved_base = Side { mint: *to, ..*base };
    for (from, into) in [
        (*mint, *to),
        (curve, new_curve),
        (ata(&curve, base), ata(&new_curve, &moved_base)),
        (ata(&curve, quote), ata(&new_curve, quote)),
        (
            program::sharing_config(mint).unwrap(),
            program::sharing_config(to).unwrap(),
        ),
    ] {
        let Some(mut account) = bench.account(&from) else {
            continue;
        };
        rewrite(&mut account.data, &keys);
        bench.svm.set_account(from, Default::default()).unwrap();
        bench.svm.set_account(into, account).unwrap();
    }
    new_curve
}

/// The addresses a trade's program may derive, by what moves each.
const ADDRESSES: [&str; 12] = [
    "the trader's volume account",
    "the trader's token account of the coin",
    "the trader's token account of the quote",
    "the volume account's token account of the quote",
    "the creator's vault",
    "the creator's vault's token account of the quote",
    "the buyback wallet's token account of the quote",
    "the fee recipient's token account of the quote",
    "the curve",
    "the curve's token account of the coin",
    "the curve's token account of the quote",
    "the coin's sharing config",
];

/// The wallets and the coin a trade's addresses are derived from.
struct Inputs {
    trader: Address,
    mint: Address,
    creator: Address,
    buyback: Address,
    fee_recipient: Address,
}

/// Inputs whose address `of` [`ADDRESSES`] is at `want(of)` tries.
fn inputs_for(state: &mut u64, base: &Side, quote: &Side, want: impl Fn(&str) -> u32) -> Inputs {
    let trader = found(state, |who| {
        let accumulator = program::user_volume_accumulator(who).unwrap();
        tries(
            &[program::seed::USER_VOLUME_ACCUMULATOR, who.as_ref()],
            &program::PROGRAM,
        ) == want(ADDRESSES[0])
            && account_tries(who, quote) == want(ADDRESSES[2])
            && account_tries(&accumulator, quote) == want(ADDRESSES[3])
    });
    let mint = found(state, |mint| {
        let curve = program::bonding_curve(mint).unwrap();
        let base = Side {
            mint: *mint,
            ..*base
        };
        tries(
            &[program::seed::BONDING_CURVE, mint.as_ref()],
            &program::PROGRAM,
        ) == want(ADDRESSES[8])
            && account_tries(&curve, &base) == want(ADDRESSES[9])
            && account_tries(&curve, quote) == want(ADDRESSES[10])
            && tries(
                &[program::seed::SHARING_CONFIG, mint.as_ref()],
                &program::FEE_PROGRAM,
            ) == want(ADDRESSES[11])
            && account_tries(&trader, &base) == want(ADDRESSES[1])
    });
    let creator = found(state, |creator| {
        let vault = program::creator_vault(creator).unwrap();
        tries(
            &[program::seed::CREATOR_VAULT, creator.as_ref()],
            &program::PROGRAM,
        ) == want(ADDRESSES[4])
            && account_tries(&vault, quote) == want(ADDRESSES[5])
    });
    let buyback = found(state, |w| account_tries(w, quote) == want(ADDRESSES[6]));
    let fee_recipient = found(state, |w| account_tries(w, quote) == want(ADDRESSES[7]));
    Inputs {
        trader,
        mint,
        creator,
        buyback,
        fee_recipient,
    }
}

/// **`bench` written with `inputs`**: the curve moved to the coin, its
/// creator written, every place of the buyback list and both fee
/// recipients the one wallet each, each wallet funded and given its
/// account of wrapped SOL where the curve is quoted in SOL, and the trader
/// the bench's, paying for itself. The curve.
fn with_inputs(
    bench: &mut Bench,
    mint: &Address,
    base: &Side,
    quote: &Side,
    i: &Inputs,
) -> Address {
    let curve = moved_to(bench, mint, base, quote, &i.mint);
    write(bench, &curve, 49, i.creator.as_ref());
    let list: Vec<u8> = (0..8).flat_map(|_| i.buyback.to_bytes()).collect();
    write(bench, &program::GLOBAL, 741, &list);
    write(bench, &program::GLOBAL, 41, i.fee_recipient.as_ref());
    write(bench, &program::GLOBAL, 483, i.fee_recipient.as_ref());
    let vault = program::creator_vault(&i.creator).unwrap();
    for wallet in [i.buyback, i.fee_recipient, vault] {
        a_wallet_at(bench, wallet, 1_000_000_000);
    }
    a_wallet_at(bench, i.trader, 100_000_000_000_000);
    (bench.trader, bench.payer) = (i.trader, i.trader);
    if quote.native {
        for wallet in [i.buyback, i.fee_recipient, vault] {
            bench
                .fund(&wallet, &quote.mint, &quote.token_program, 0)
                .unwrap();
        }
    }
    curve
}

/// **A recorded curve, flagged, with every address a trade derives at its
/// first try**: the case, the bench, the coin and the curve after the
/// move, and the two sides.
fn at_one_try(
    name: &str,
    cashback: bool,
    mayhem: bool,
    state: &mut u64,
) -> (Case, Bench, Address, Address, Side, Side) {
    let (case, mut bench, mint, _) = flagged(name, cashback, mayhem);
    let pair = open(&bench, &case).pair();
    let i = inputs_for(state, &pair.base, &pair.quote, |_| 1);
    let curve = with_inputs(&mut bench, &mint, &pair.base, &pair.quote, &i);
    let base = Side {
        mint: i.mint,
        ..pair.base
    };
    (case, bench, i.mint, curve, base, pair.quote)
}

/// The three instructions of a family: a buy of a pinned spend, a buy of
/// a pinned output, a sale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    BuyExactIn,
    Buy,
    Sell,
}

const KINDS: [Kind; 3] = [Kind::BuyExactIn, Kind::Buy, Kind::Sell];

/// What a trade's leg declared and what its instructions burnt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Burnt {
    /// The leg's number.
    declared: u32,
    /// What its instructions burnt together.
    leg: u64,
    /// What the creation of the accumulator burnt, where the leg carried
    /// it.
    creation: Option<u64>,
    /// What the leg declares for the wallets' accounts
    /// ([`wallets_declared`]), which carry nothing of their owners' here.
    wallets: u32,
}

impl Burnt {
    /// How far under what the leg declared its instructions burnt, the
    /// wallets' accounts apart: they carry nothing of their owners' here.
    fn under(&self) -> i64 {
        i64::from(self.declared) - i64::from(self.wallets) - i64::try_from(self.leg).unwrap()
    }
}

/// **A trade of `kind` on the curve of `mint`, by the bench's trader,
/// sized by `amount` of what goes in**, with the output pinned at half of
/// what that amount pays where the kind pins it, or at `pinned` where it
/// is given. Built from the bench, sent beside the creation of its token
/// accounts, and held to what every trade is held to. `Ok(None)` where
/// the module has no price for it; `Err` with the program's error where
/// the program refused it.
fn a_trade(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    mint: &Address,
    kind: Kind,
    amount: u64,
    pinned: Option<u64>,
) -> Result<Option<Burnt>, String> {
    let found = MODULE.derive(mint);
    let pool = MODULE
        .open(&found[0], &bench.chain())
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let pair = pool.pair();
    let input = if kind == Kind::Sell {
        pair.base.mint
    } else {
        pair.quote.mint
    };
    let (mode, amount_in, amount_out) = if kind == Kind::Buy {
        let want = match pinned {
            Some(want) => want,
            None => {
                let Ok(paid) = quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    return Ok(None);
                };
                (paid.amount / 2).max(1)
            }
        };
        let Ok(takes) = quote(bench, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST) else {
            return Ok(None);
        };
        (Mode::ExactOut, takes.amount, want)
    } else {
        let Ok(paid) = quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) else {
            return Ok(None);
        };
        (Mode::ExactIn, amount, paid.amount)
    };
    let req = request(bench, &*pool, &input, amount_in, amount_out, mode);
    let wallets = wallets_declared(bench, &*pool, kind);
    let sent = swap(bench, &*pool, &req).unwrap_or_else(|decline| panic!("{what}: {decline}"));
    let ran = sent.ran()?;
    holds(bench, case, &*pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let units = &ran.outcome.units;
    assert!(ran.leg.before.len() <= 2, "{what}");
    Ok(Some(Burnt {
        declared: ran.leg.compute_units,
        leg: ran.leg_units(),
        creation: ran
            .leg
            .before
            .last()
            .filter(|ix| ix.program_id == program::PROGRAM)
            .map(|_| units[units.len() - 2]),
        wallets,
    }))
}

/// [`a_trade`] where the program is to run it.
fn a_trade_ran(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    mint: &Address,
    kind: Kind,
    amount: u64,
) -> Option<Burnt> {
    a_trade(what, case, bench, mint, kind, amount, None)
        .unwrap_or_else(|why| panic!("{what}: {why}"))
}

/// What a trade spends, sells or pins at one size: a SOL or ten of a
/// quote token in, a million coins out.
fn one_size(kind: Kind, native: bool) -> u64 {
    match (kind, native) {
        (Kind::Sell, _) => 1_000_000_000_000,
        (_, true) => 100_000_000,
        (_, false) => 10_000_000,
    }
}

/// **A leg declares what its trade burns, by the addresses the program
/// derives.** The program finds each address a trade names as the chain
/// derives it, some of them twice, and each address it tries on the way
/// burns 1,500 units. A leg counts them from the bumps of its own
/// derivations: the trader's, the coin's, the creator's and the
/// wallets' the program's `Global` lists.
///
/// On a curve quoted in SOL and one quoted in a token, each traded with
/// both families, every input is written so that every address is at one
/// try, then each address alone at six: the trader, the coin (the curve
/// moved to it), the creator, the buyback wallet and the fee recipient.
/// A wallet's first buy, which carries the creation of its volume
/// account, then a trade of each kind: every trade is held to what a
/// trade is held to, and each burns under its leg's number by the same
/// units at one try and at six. What a leg declares more at six tries is
/// 7,500 units for each time the family derives the address, and nothing
/// where it does not.
#[test]
fn a_leg_declares_what_its_trade_burns_by_the_addresses_the_program_derives() {
    let mut state = 0x7ad0_u64;
    let mut swaps = 0u32;
    // By curve, family and address: what a leg declares more at six tries.
    let mut counted: Vec<(&str, bool, &str, u32)> = Vec::new();
    for (name, cashback) in [
        ("pumpfun-sol", false),
        ("pumpfun-sol", true),
        ("pumpfun-token-quote-own-rate", false),
        ("pumpfun-token-quote-own-rate", true),
    ] {
        let (case, fresh, mint, _) = flagged(name, cashback, false);
        let pair = open(&fresh, &case).pair();
        for address in ADDRESSES {
            let at = |tries: u32, state: &mut u64| {
                let i = inputs_for(state, &pair.base, &pair.quote, |of| {
                    if of == address {
                        tries
                    } else {
                        1
                    }
                });
                let mut bench = fresh.clone();
                with_inputs(&mut bench, &mint, &pair.base, &pair.quote, &i);
                let what = format!("{name}, {cashback}: {address} at {tries} tries");
                let mut burnt = Vec::new();
                for kind in [Kind::BuyExactIn].into_iter().chain(KINDS) {
                    let size = one_size(kind, pair.quote.native);
                    burnt.push(
                        a_trade_ran(&what, &case, &mut bench, &i.mint, kind, size)
                            .unwrap_or_else(|| panic!("{what}: {kind:?}: no price")),
                    );
                }
                burnt
            };
            let (one, six) = (at(1, &mut state), at(6, &mut state));
            swaps += 8;
            assert!(one[0].creation.is_some() && one[1].creation.is_none());
            for (a, b) in one.iter().zip(&six) {
                assert_eq!(a.under(), b.under(), "{name}, {cashback}: {address}");
            }
            let more: Vec<u32> = one
                .iter()
                .zip(&six)
                .skip(1)
                .map(|(a, b)| b.declared - a.declared)
                .collect();
            assert!(more.iter().all(|m| *m == more[0]), "{name}: {address}");
            counted.push((name, cashback, address, more[0]));
        }
    }
    println!("{swaps} trades; a leg declares more at six tries than at one: {counted:#?}");
    assert_eq!(swaps, 384);
    let by = |name: &str, cashback: bool| -> Vec<u32> {
        counted
            .iter()
            .filter(|(n, c, _, _)| *n == name && *c == cashback)
            .map(|(_, _, _, more)| *more)
            .collect()
    };
    // In the order of `ADDRESSES`.
    assert_eq!(
        by("pumpfun-sol", false),
        [7_500, 0, 0, 0, 0, 0, 0, 0, 7_500, 7_500, 7_500, 0]
    );
    assert_eq!(
        by("pumpfun-sol", true),
        [7_500, 0, 0, 7_500, 7_500, 7_500, 7_500, 7_500, 7_500, 7_500, 7_500, 7_500]
    );
    assert_eq!(
        by("pumpfun-token-quote-own-rate", false),
        [7_500, 0, 0, 0, 0, 0, 7_500, 0, 7_500, 7_500, 15_000, 0]
    );
    assert_eq!(
        by("pumpfun-token-quote-own-rate", true),
        [7_500, 0, 0, 15_000, 7_500, 15_000, 15_000, 15_000, 7_500, 7_500, 15_000, 7_500]
    );
}

/// The token accounts of `mint` among `holders` that hold it.
fn holding(bench: &Bench, holders: &[Address], mint: &Address) -> Vec<Address> {
    holders
        .iter()
        .filter(|key| {
            bench
                .account(key)
                .is_some_and(|a| a.data.len() >= 165 && a.data[..32] == mint.to_bytes())
        })
        .copied()
        .collect()
}

/// Appends an extension to a Token-2022 mint or token account of the
/// bench: its type, its length and its value, after the ones it has.
fn add_extension(bench: &mut Bench, key: &Address, kind: u16, value: &[u8]) {
    let mut account = bench.account(key).unwrap();
    assert_eq!(account.owner, TOKEN_2022_PROGRAM, "{key}");
    let data = &mut account.data;
    let is_mint = data.len() == 82 || (data.len() > 165 && data[165] == 1);
    if data.len() < 166 {
        data.resize(165, 0);
        data.push(if is_mint { 1 } else { 2 });
    }
    let mut at = 166;
    while at + 4 <= data.len() {
        if u16::from_le_bytes([data[at], data[at + 1]]) == 0 {
            break;
        }
        at += 4 + usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
    }
    data.truncate(at);
    data.extend_from_slice(&kind.to_le_bytes());
    data.extend_from_slice(&(value.len() as u16).to_le_bytes());
    data.extend_from_slice(value);
    account.lamports = account.lamports.max(100_000_000);
    bench.svm.set_account(*key, account).unwrap();
}

/// **Appends an extension to `mint`**, and gives each of its accounts
/// among `holders` the entry such a mint obliges its accounts to carry:
/// the fee's, the pause's, the hook's.
fn extend(bench: &mut Bench, holders: &[Address], mint: &Address, kind: u16, value: &[u8]) {
    add_extension(bench, mint, kind, value);
    let obliged: Option<(u16, &[u8])> = match kind {
        1 => Some((2, &[0u8; 8][..])),
        14 => Some((15, &[0u8][..])),
        26 => Some((27, &[][..])),
        _ => None,
    };
    if let Some((on_account, value)) = obliged {
        for key in holding(bench, holders, mint) {
            add_extension(bench, &key, on_account, value);
        }
    }
}

/// Writes `entries` on `mint` before the extensions it has.
fn prepend(bench: &mut Bench, mint: &Address, entries: &[(u16, usize)]) {
    let mut account = bench.account(mint).unwrap();
    let has = account.data.split_off(166);
    for (kind, len) in entries {
        account.data.extend_from_slice(&kind.to_le_bytes());
        account.data.extend_from_slice(&(*len as u16).to_le_bytes());
        account.data.extend(std::iter::repeat_n(0u8, *len));
    }
    account.data.extend_from_slice(&has);
    account.lamports = account.lamports.max(100_000_000);
    bench.svm.set_account(*mint, account).unwrap();
}

/// Writes `more` bytes of nothing after the extensions of `mint`.
fn pad(bench: &mut Bench, mint: &Address, more: usize) {
    let mut account = bench.account(mint).unwrap();
    let len = account.data.len();
    account.data.resize(len + more, 0);
    account.lamports = account.lamports.max(100_000_000);
    bench.svm.set_account(*mint, account).unwrap();
}

/// A transfer fee of two schedules, each an epoch, a maximum and a rate
/// in basis points.
fn fee_of(older: (u64, u64, u16), newer: (u64, u64, u16)) -> Vec<u8> {
    let mut value = vec![0u8; 72];
    for (epoch, maximum, rate) in [older, newer] {
        value.extend_from_slice(&epoch.to_le_bytes());
        value.extend_from_slice(&maximum.to_le_bytes());
        value.extend_from_slice(&rate.to_le_bytes());
    }
    value
}

/// Extensions a transfer does not look for and that oblige nothing of an
/// account: a close authority, a scaled amount, interest, the two of
/// confidential transfers, a group pointer.
const OTHERS: [(u16, usize); 6] = [(3, 32), (25, 56), (10, 52), (4, 65), (16, 129), (20, 64)];

/// What a mint is written with, by name: each is a state the module
/// quotes, and the program trades as it does the mint without it.
const WRITTEN: [&str; 14] = [
    "one extension more",
    "three more",
    "six more",
    "three more, before its own",
    "a permanent delegate",
    "a pause, off",
    "a hook with no program",
    "a fee that takes nothing",
    "a fee capped at nothing",
    "two bytes after its extensions",
    "eight bytes after its extensions",
    "5,000 bytes after its extensions",
    "bytes after its extensions, to a byte short of a multiple of 250",
    "bytes after its extensions, to a multiple of 250",
];

/// Writes `what` of [`WRITTEN`] on `mint`, and on its accounts among
/// `holders` what it obliges them to carry.
fn write_on(bench: &mut Bench, holders: &[Address], mint: &Address, what: &str) {
    let others = |bench: &mut Bench, n: usize| {
        for (kind, len) in &OTHERS[..n] {
            extend(bench, holders, mint, *kind, &vec![0; *len]);
        }
    };
    let to_250s = |bench: &mut Bench, short: bool| {
        let len = bench.account(mint).unwrap().data.len();
        let to = (len + 8).div_ceil(250) * 250 - usize::from(short);
        pad(bench, mint, to - len);
    };
    match what {
        "one extension more" => others(bench, 1),
        "three more" => others(bench, 3),
        "six more" => others(bench, 6),
        "three more, before its own" => prepend(bench, mint, &OTHERS[..3]),
        "a permanent delegate" => extend(bench, holders, mint, 12, &[0; 32]),
        "a pause, off" => extend(bench, holders, mint, 26, &[0; 33]),
        "a hook with no program" => extend(bench, holders, mint, 14, &[0; 64]),
        "a fee that takes nothing" => {
            extend(bench, holders, mint, 1, &fee_of((0, 0, 0), (0, 0, 0)))
        }
        "a fee capped at nothing" => {
            extend(bench, holders, mint, 1, &fee_of((0, 0, 100), (0, 0, 100)))
        }
        "two bytes after its extensions" => pad(bench, mint, 2),
        "eight bytes after its extensions" => pad(bench, mint, 8),
        "5,000 bytes after its extensions" => pad(bench, mint, 5_000),
        "bytes after its extensions, to a byte short of a multiple of 250" => to_250s(bench, true),
        "bytes after its extensions, to a multiple of 250" => to_250s(bench, false),
        other => panic!("{other}"),
    }
}

/// **A leg declares what its trade burns, by the mints it moves.** Under
/// Token-2022 a transfer burns by the extensions its mint carries, and
/// the program itself looks through the quote's mint for a transfer fee
/// at every trade: a leg counts both from the two mints, as the curve
/// read them when it was opened. It does not look through the coin's.
///
/// On a curve quoted in a token under Token-2022 of each family and a
/// mayhem one, and the coin of a curve quoted in SOL of the second
/// family and of the mayhem coin quoted in USDC, each mint under
/// Token-2022 is written with more than it carries: extensions a transfer
/// does not look for, after its own and before them; each of the four it
/// looks for, saying nothing that stops a trade; a fee neither schedule of
/// which takes anything, and one capped at nothing; and bytes after the
/// last extension, two, eight and five thousand, and to a length that is
/// a multiple of 250 and to one byte short of it. Every address at one
/// try, a wallet's first buy and then a trade of each kind, held to what a
/// trade is held to.
///
/// And the same on the curve as it is. What a mint is written with moves
/// no amount, so the two trades differ by the mints alone: each burns
/// under its leg's number by the same units as the same trade on the
/// curve as it is, to the unit, whatever was written but a fee, which is
/// declared at the most its computing burns.
#[test]
fn a_leg_declares_what_its_trade_burns_by_its_mints() {
    let mut state = 0x7ad1_u64;
    let (mut states, mut swaps, mut to_the_unit) = (0u32, 0u32, 0u32);
    let mut fee_under_most = 0i64;
    for (name, cashback, mayhem) in [
        ("pumpfun-token-quote-own-rate", false, false),
        ("pumpfun-token-quote-own-rate", true, false),
        ("pumpfun-token-quote-own-rate", false, true),
        ("pumpfun-sol", true, false),
        ("pumpfun-usdc-mayhem", true, true),
    ] {
        let (case, fresh, mint, curve, base, quote_side) =
            at_one_try(name, cashback, mayhem, &mut state);
        let run = |mut bench: Bench, on: &str| -> Vec<Burnt> {
            [Kind::BuyExactIn]
                .into_iter()
                .chain(KINDS)
                .map(|kind| {
                    let what = format!("{name}, {cashback}, {mayhem}: {on}: {kind:?}");
                    let size = one_size(kind, quote_side.native);
                    a_trade_ran(&what, &case, &mut bench, &mint, kind, size)
                        .unwrap_or_else(|| panic!("{what}: no price"))
                })
                .collect()
        };
        let plain = run(fresh.clone(), "as it is");
        for side in [base, quote_side] {
            if side.token_program != TOKEN_2022_PROGRAM {
                continue;
            }
            let holders = [dad_token::pda::ata(&curve, &side.token_program, &side.mint).unwrap()];
            // A mint that carries a hook already is that state as it is:
            // a second one is no mint the program makes.
            let hooked = dad_token::mint::extensions(&fresh.account(&side.mint).unwrap().data)
                .unwrap()
                .any(|entry| entry.is_ok_and(|(kind, _)| kind == 14));
            for what in WRITTEN {
                if hooked && what == "a hook with no program" {
                    continue;
                }
                let mut bench = fresh.clone();
                write_on(&mut bench, &holders, &side.mint, what);
                states += 1;
                let written = run(bench, &format!("{what} on {}", side.mint));
                for (burnt, as_it_is) in written.iter().zip(&plain) {
                    swaps += 1;
                    if what.starts_with("a fee") {
                        assert!(burnt.under() >= as_it_is.under(), "{name}: {what}");
                        fee_under_most = fee_under_most.max(burnt.under() - as_it_is.under());
                    } else {
                        assert_eq!(burnt.under(), as_it_is.under(), "{name}: {what}");
                        to_the_unit += 1;
                    }
                }
            }
        }
    }
    println!(
        "{states} states, {swaps} trades, {to_the_unit} to the unit of the same trade on the \
         curve as it is; a fee declared over its burn by {fee_under_most} at the most"
    );
    assert_eq!((states, swaps, to_the_unit), (109, 436, 372));
    // A fee is declared at the most its computing burns, and a transfer
    // of a mint with a fee at the most such a transfer burns
    // (`dad_token::compute`): together, up to this much over the burn of
    // a fee that takes nothing.
    assert_eq!(fee_under_most, 1_353);
}

/// The most a token balance of the grid holds, and the most lamports.
const MOST: u64 = u64::MAX - 10_000_000;
const MOST_LAMPORTS: u64 = 1 << 61;

/// **The curve's numbers written**: its virtual reserves `vt` and `vq`,
/// its real ones three quarters of the first and half of the second (no
/// more lamports than [`MOST_LAMPORTS`]), its supply on the curve and on
/// the mint, and its token accounts and lamports holding what those say.
/// `false` where a real reserve would be none.
fn write_numbers(
    bench: &mut Bench,
    curve: &Address,
    base: &Side,
    quote: &Side,
    (vt, vq, supply): (u64, u64, u64),
) -> bool {
    let rt = (vt / 4) * 3;
    let rq = if quote.native {
        (vq / 2).min(MOST_LAMPORTS)
    } else {
        vq / 2
    };
    if rt == 0 || rq == 0 {
        return false;
    }
    for (at, value) in [(8, vt), (16, vq), (24, rt), (32, rq), (40, supply)] {
        write(bench, curve, at, &value.to_le_bytes());
    }
    write(bench, &base.mint, 36, &supply.to_le_bytes());
    let vault = dad_token::pda::ata(curve, &base.token_program, &base.mint).unwrap();
    write(bench, &vault, 64, &rt.to_le_bytes());
    let mut account = bench.account(curve).unwrap();
    let held = BondingCurve::decode(&account.data).unwrap();
    let fees = held
        .creator_fee
        .unwrap_or(0)
        .saturating_add(held.protocol_fees.unwrap_or(0));
    if quote.native {
        account.lamports = bench
            .svm
            .minimum_balance_for_rent_exemption(account.data.len())
            + rq
            + fees;
        bench.svm.set_account(*curve, account).unwrap();
    } else {
        let quote_vault = dad_token::pda::ata(curve, &quote.token_program, &quote.mint).unwrap();
        write(
            bench,
            &quote_vault,
            64,
            &rq.saturating_add(fees).to_le_bytes(),
        );
    }
    true
}

/// The coin of the curve and its account of it moved under SPL Token: a
/// coin of the program from before Token-2022.
fn coin_under_spl_token(bench: &mut Bench, curve: &Address, mint: &Address) {
    let mut coin = bench.account(mint).unwrap();
    coin.owner = TOKEN_PROGRAM;
    coin.data.truncate(82);
    bench.svm.set_account(*mint, coin).unwrap();
    let old = dad_token::pda::ata(curve, &TOKEN_2022_PROGRAM, mint).unwrap();
    let mut vault = bench.account(&old).unwrap();
    vault.owner = TOKEN_PROGRAM;
    vault.data.truncate(165);
    bench.svm.set_account(old, Default::default()).unwrap();
    bench
        .svm
        .set_account(
            dad_token::pda::ata(curve, &TOKEN_PROGRAM, mint).unwrap(),
            vault,
        )
        .unwrap();
}

/// By family (the first: V3), quote in SOL or not, and instruction: the
/// least and the most a trade burnt under what its leg declared.
type Under = std::collections::BTreeMap<(bool, bool, Kind), (i64, i64)>;

/// **The recorded curve `name` as the proofs at the largest numbers
/// trade it**: written as a coin that pays cashback or not and a mayhem
/// coin or not, every address at one try (drawn from `state`), and with
/// what `written` says besides, the coin under SPL Token or a fee on the
/// quote that takes nothing and names a rate; a wallet that holds more
/// than it spends has made its first buy. The case, the bench, the coin,
/// the curve and the two sides.
fn written_for_the_grid(
    name: &str,
    written: &str,
    cashback: bool,
    mayhem: bool,
    state: &mut u64,
) -> (Case, Bench, Address, Address, Side, Side) {
    let (case, mut held, mint, curve, base, quote_side) =
        if written.is_empty() || written == "a fee on the quote" {
            at_one_try(name, cashback, mayhem, state)
        } else {
            let (case, mut bench, mint, curve) = flagged(name, cashback, mayhem);
            coin_under_spl_token(&mut bench, &curve, &mint);
            let pair = open(&bench, &case).pair();
            let i = inputs_for(state, &pair.base, &pair.quote, |_| 1);
            let curve = with_inputs(&mut bench, &mint, &pair.base, &pair.quote, &i);
            let base = Side {
                mint: i.mint,
                ..pair.base
            };
            (case, bench, i.mint, curve, base, pair.quote)
        };
    if written == "a fee on the quote" {
        let holders =
            [dad_token::pda::ata(&curve, &quote_side.token_program, &quote_side.mint).unwrap()];
        write_on(
            &mut held,
            &holders,
            &quote_side.mint,
            "a fee capped at nothing",
        );
    }
    let what = format!("{name}{written}, {cashback}, {mayhem}");
    let trader = held.trader;
    a_wallet_at(&mut held, trader, 1 << 63);
    let small = one_size(Kind::BuyExactIn, quote_side.native) / 10;
    a_trade_ran(&what, &case, &mut held, &mint, Kind::BuyExactIn, small)
        .unwrap_or_else(|| panic!("{what}: the wallet's first buy"));
    (case, held, mint, curve, base, quote_side)
}

/// **A leg declares what its trade burns at the largest numbers a curve
/// holds.** What the program burns moves with the numbers its arithmetic
/// handles, and a leg's own number is the most a search made to reach
/// them found, and a hundred units.
///
/// On every recorded curve, written as a coin that pays cashback or not
/// and a mayhem coin or not, and two more written, the coin quoted in
/// SOL under SPL Token and the curve quoted in a token with a fee on its
/// quote that takes nothing and names a rate: every address at one try,
/// a wallet that holds its accounts trades, with each instruction, on
/// states written for it, the virtual reserves of the coin and of the
/// quote, the supply and the size each at a thousand atoms, at 2^53 and
/// at the most a balance holds, in every combination. Every trade the
/// module prices and the program runs is held to what a trade is held
/// to: its leg declares no less than it burnt. A virtual reserve and a
/// trade's amount that add up past a u64 are refused at the quote, not
/// sent to fail with the program's error 6024. The curves are traded on
/// threads of their own.
#[test]
fn a_leg_declares_what_its_trade_burns_at_the_largest_numbers() {
    const GRID: [u64; 3] = [1 << 10, 1 << 53, MOST];
    let curves: [(&str, &str); 11] = [
        ("pumpfun-cashback", ""),
        ("pumpfun-mayhem", ""),
        ("pumpfun-mayhem-empty", ""),
        ("pumpfun-sol", ""),
        ("pumpfun-sol-late", ""),
        ("pumpfun-token-quote", ""),
        ("pumpfun-token-quote-empty", ""),
        ("pumpfun-token-quote-own-rate", ""),
        ("pumpfun-usdc-mayhem", ""),
        ("pumpfun-sol", "the coin under SPL Token"),
        ("pumpfun-token-quote-own-rate", "a fee on the quote"),
    ];
    let ran: Vec<(Under, u32)> = std::thread::scope(|scope| {
        let threads: Vec<_> = curves
            .iter()
            .enumerate()
            .map(|(at, (name, written))| {
                scope.spawn(move || {
                    let mut under = Under::new();
                    let mut swaps = 0u32;
                    for (cashback, mayhem) in
                        [(false, false), (true, false), (false, true), (true, true)]
                    {
                        let mut state = 0x7ad2_u64 ^ ((at as u64) << 8);
                        let (case, held, mint, curve, base, quote_side) =
                            written_for_the_grid(name, written, cashback, mayhem, &mut state);
                        let what = format!("{name}{written}, {cashback}, {mayhem}");
                        let first = !cashback;
                        for kind in KINDS {
                            let top = if quote_side.native && kind != Kind::Sell {
                                MOST_LAMPORTS
                            } else {
                                MOST
                            };
                            for vt in GRID {
                                for vq in GRID {
                                    for supply in GRID {
                                        for size in [GRID[0], GRID[1], top] {
                                            let mut bench = held.clone();
                                            if !write_numbers(
                                                &mut bench,
                                                &curve,
                                                &base,
                                                &quote_side,
                                                (vt, vq, supply),
                                            ) {
                                                continue;
                                            }
                                            let on = format!(
                                                "{what}: {kind:?} of {size} on {vt}, {vq}, {supply}"
                                            );
                                            match a_trade(
                                                &on, &case, &mut bench, &mint, kind, size, None,
                                            ) {
                                                Ok(Some(burnt)) => {
                                                    let entry = under
                                                        .entry((first, quote_side.native, kind))
                                                        .or_insert((i64::MAX, i64::MIN));
                                                    *entry = (
                                                        entry.0.min(burnt.under()),
                                                        entry.1.max(burnt.under()),
                                                    );
                                                    swaps += 1;
                                                }
                                                Ok(None) => {}
                                                Err(why) => panic!("{on}: {why}"),
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    (under, swaps)
                })
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let mut under = Under::new();
    let mut swaps = 0u32;
    for (each, n) in ran {
        swaps += n;
        for (at, (least, most)) in each {
            let entry = under.entry(at).or_insert((i64::MAX, i64::MIN));
            *entry = (entry.0.min(least), entry.1.max(most));
        }
    }
    println!("{swaps} trades; under: {under:?}");
    assert_eq!(swaps, 3_420, "trades at a quote the program can run");
    // By family (the first: V3), quote in SOL or not, and instruction: the
    // closest and the furthest a trade burnt under its leg's number. The
    // program's own number is the most a trade of the kind burnt in the
    // search and the climb, and a hundred units: the hundred are at the
    // states the climb ended on
    // ([`a_trade_at_a_state_a_climb_ended_on_burns_what_its_leg_declares`]),
    // and the closest here is more.
    assert_eq!(
        under.into_iter().collect::<Vec<_>>(),
        [
            ((false, false, Kind::BuyExactIn), (132, 2_075)),
            ((false, false, Kind::Buy), (217, 2_455)),
            ((false, false, Kind::Sell), (113, 2_541)),
            ((false, true, Kind::BuyExactIn), (119, 3_583)),
            ((false, true, Kind::Buy), (107, 3_573)),
            ((false, true, Kind::Sell), (106, 1_701)),
            ((true, false, Kind::BuyExactIn), (127, 1_925)),
            ((true, false, Kind::Buy), (217, 2_219)),
            ((true, false, Kind::Sell), (113, 2_045)),
            ((true, true, Kind::BuyExactIn), (119, 1_966)),
            ((true, true, Kind::Buy), (107, 1_980)),
            ((true, true, Kind::Sell), (106, 1_698)),
        ]
    );
}

/// The curves the climb ran on: the recorded curve, what is written on
/// it besides, a coin that pays cashback, a mayhem coin
/// ([`written_for_the_grid`]).
const CLIMBS: [(&str, &str, bool, bool); 12] = [
    ("pumpfun-token-quote-own-rate", "", false, false),
    ("pumpfun-token-quote-own-rate", "", true, false),
    ("pumpfun-token-quote-own-rate", "", false, true),
    ("pumpfun-token-quote-own-rate", "", true, true),
    (
        "pumpfun-token-quote-own-rate",
        "a fee on the quote",
        false,
        false,
    ),
    (
        "pumpfun-token-quote-own-rate",
        "a fee on the quote",
        true,
        false,
    ),
    ("pumpfun-sol", "", false, false),
    ("pumpfun-sol", "", true, false),
    ("pumpfun-sol", "the coin under SPL Token", false, false),
    ("pumpfun-sol", "the coin under SPL Token", true, false),
    ("pumpfun-usdc-mayhem", "", false, false),
    ("pumpfun-usdc-mayhem", "", true, false),
];

/// A state a climb ended on: the curve, by its place in [`CLIMBS`]; the
/// instruction; the virtual reserves of the coin and of the quote, the
/// supply and the size (the output for `Kind::Buy`, the input otherwise).
type Climbed = (usize, Kind, [u64; 4]);

/// The most a virtual reserve of SOL and a spend of it are here: 2^60
/// lamports, more than all the SOL there is.
const MOST_SOL: u64 = 1 << 60;

/// **The states the climbs ended on**, the closest to its leg's number
/// of each curve of [`CLIMBS`] and instruction
/// ([`a_trade_at_a_state_a_climb_ended_on_burns_what_its_leg_declares`]).
/// Those of the curves quoted in a token under Token-2022 and in SOL,
/// of each family, set the program's own numbers; that of the mayhem
/// coin's sale of the second family, what such a coin burns less.
const CLIMBED: [Climbed; 36] = [
    // The curve quoted in a token under Token-2022, first family.
    (
        0,
        Kind::BuyExactIn,
        [
            243_548_622_240_287_763,
            1_780_092_877_992_309_840,
            9_414_488_090_220_485_770,
            210_339_604_167_884,
        ],
    ),
    (
        0,
        Kind::Buy,
        [
            4_623_353_840,
            12_516_231_640_608_672_039,
            12_791_443_608_667_946_835,
            3,
        ],
    ),
    (
        0,
        Kind::Sell,
        [
            10_135_332_544_589_900,
            18_435_143_472_090_806_146,
            5_932_010_066_774_337_516,
            6_330_756_975_345_096,
        ],
    ),
    // The same, second family.
    (
        1,
        Kind::BuyExactIn,
        [
            25_100_085_582_403_102,
            3_729_797_469_986_301_251,
            1_409_902_387_194_087_086,
            1_170_937_621_278_220,
        ],
    ),
    (
        1,
        Kind::Buy,
        [
            4_516_151_088,
            12_518_311_746_731_751_820,
            13_529_458_267_875_369_273,
            3,
        ],
    ),
    (
        1,
        Kind::Sell,
        [
            9_007_340_988_661_760,
            17_870_241_960_025_637_730,
            8_356_088_360_726_093_714,
            8_444_769_324_081_549,
        ],
    ),
    // The same, a mayhem coin, first family.
    (
        2,
        Kind::BuyExactIn,
        [
            313_408_748_451_052_309,
            5_745_359_701_470_526_854,
            17_089_635_373_638_978_270,
            21_522_850_620_379,
        ],
    ),
    (
        2,
        Kind::Buy,
        [
            4_516_151_088,
            12_516_231_640_576_158_203,
            9_034_495_409_028_825_028,
            3,
        ],
    ),
    (
        2,
        Kind::Sell,
        [
            9_588_302_073_650_246,
            18_434_164_346_498_403_753,
            7_561_205_562_442_696_718,
            9_199_783_592_828_659,
        ],
    ),
    // The same, a mayhem coin, second family.
    (
        3,
        Kind::BuyExactIn,
        [
            10_510_837_910_689_756,
            90_819_258_123_861_502,
            11_457_251_813_716_664_939,
            1_695_281_293_493_699,
        ],
    ),
    (
        3,
        Kind::Buy,
        [
            4_516_151_088,
            12_516_231_640_597_882_355,
            9_030_872_897_208_761_218,
            3,
        ],
    ),
    (
        3,
        Kind::Sell,
        [
            9_013_934_233_298_291,
            18_442_241_569_556_548_860,
            8_368_870_638_301_757_842,
            5_696_879_967_500_176,
        ],
    ),
    // The same with a fee on its quote, first family.
    (
        4,
        Kind::BuyExactIn,
        [
            313_822_128_892_174,
            305_579_383_448_742_390,
            77_547_810_967_859_170,
            1_296_761_053_369_206,
        ],
    ),
    (
        4,
        Kind::Buy,
        [
            4_618_239_560,
            18_254_803_297_119_300_341,
            8_957_752_869_198_267_608,
            46_085_929,
        ],
    ),
    (
        4,
        Kind::Sell,
        [
            9_012_731_176_815_027,
            15_978_147_247_687_669_819,
            3_792_485_361_428_227_833,
            7_178_840_342_884_089,
        ],
    ),
    // The same, second family.
    (
        5,
        Kind::BuyExactIn,
        [
            16_167_610_063_539_304,
            4_243_959_319_540_764_704,
            232_010_276_240_535_285,
            1_572_541_380_217_226,
        ],
    ),
    (
        5,
        Kind::Buy,
        [
            4_473_888_958,
            16_503_197_507_702_420_993,
            7_888_663_964_763_817_919,
            50_046_314,
        ],
    ),
    (
        5,
        Kind::Sell,
        [
            9_332_697_680_091_740,
            17_257_099_491_233_595_793,
            4_728_536_960_096_858_440,
            9_006_742_940_300_686,
        ],
    ),
    // The curve quoted in SOL, first family.
    (
        6,
        Kind::BuyExactIn,
        [
            2_268_986_411_579_832,
            115_531_924_355_205_003,
            4_954_631_008_464_168_359,
            1_179_858_857_327_477,
        ],
    ),
    (
        6,
        Kind::Buy,
        [
            22_982_159_747_903_912,
            424_866_900_291_581_536,
            7_114_895_006_397_198_270,
            2_597_985_863_397_477,
        ],
    ),
    (
        6,
        Kind::Sell,
        [
            36_197_188_927_675_774,
            1_114_589_146_746_712_840,
            3_306_731_640_969_867_849,
            7_242_456_092_633_663,
        ],
    ),
    // The same, second family.
    (
        7,
        Kind::BuyExactIn,
        [
            9_014_361_158_365_764,
            380_028_845_703_002_313,
            3_635_602_001_891_979_505,
            1_450_949_061_820_963,
        ],
    ),
    (
        7,
        Kind::Buy,
        [
            173_239_318_473_792_332,
            1_152_921_504_606_846_976,
            12_533_830_167_567_064_534,
            2_931_515_559_882_714,
        ],
    ),
    (
        7,
        Kind::Sell,
        [
            132_806_123_143_017_223,
            1_152_287_723_255_442_424,
            4_083_401_503_912_971_995,
            10_182_255_943_084_602,
        ],
    ),
    // The same with the coin under SPL Token, first family.
    (
        8,
        Kind::BuyExactIn,
        [
            1_436_884_335_474_653,
            9_043_483_169_544_809,
            16_453_272_521_919_760_493,
            1_079_518_660_484_523,
        ],
    ),
    (
        8,
        Kind::Buy,
        [
            5_129_444_381_290_050,
            270_353_647_053_933_711,
            2_254_676_860_762_835_987,
            1_791_155_582_194_432,
        ],
    ),
    (
        8,
        Kind::Sell,
        [
            8_933_541_520_663_230,
            9_077_050_713_776_392,
            18_435_375_557_680_507_220,
            7_182_997_940_775_147,
        ],
    ),
    // The same, second family.
    (
        9,
        Kind::BuyExactIn,
        [
            4_503_602_122_714_450,
            9_011_992_482_371_502,
            18_446_735_506_134_649_914,
            1_561_126_318_657_050,
        ],
    ),
    (
        9,
        Kind::Buy,
        [
            5_319_064_547_095_885,
            1_152_921_504_606_846_976,
            1_455_855_291_331_976_717,
            683_238_143_558_863,
        ],
    ),
    (
        9,
        Kind::Sell,
        [
            5_346_548_289_150,
            533_881_802_899_313_548,
            515_938_029_083_866,
            736_387_041_372,
        ],
    ),
    // The curve quoted in USDC, first family.
    (
        10,
        Kind::BuyExactIn,
        [
            11_268_611_493_660_325,
            57_578_362_429_584_292,
            11_730_483_479_752_033_178,
            772_773_595_606_388,
        ],
    ),
    (
        10,
        Kind::Buy,
        [
            4_516_151_088,
            12_516_231_640_630_170_071,
            9_029_924_048_231_419_073,
            3,
        ],
    ),
    (
        10,
        Kind::Sell,
        [
            9_042_396_845_119_418,
            18_426_520_479_040_349_385,
            8_069_382_973_332_230_226,
            6_752_513_066_593_993,
        ],
    ),
    // The same, second family.
    (
        11,
        Kind::BuyExactIn,
        [
            7_947_575_493_370_945_131,
            13_662_917_888_121_769_548,
            11_496_501_842_799_545_531,
            52_011_332_807_884,
        ],
    ),
    (
        11,
        Kind::Buy,
        [
            4_510_459_724,
            12_516_037_663_819_794_487,
            12_901_286_581_864_732_646,
            3,
        ],
    ),
    (
        11,
        Kind::Sell,
        [
            9_299_755_886_065_018,
            18_369_497_036_140_594_193,
            8_556_917_658_156_015_986,
            8_792_811_801_501_868,
        ],
    ),
];

/// **A leg declares what its trade burns at the states a climb ended
/// on.** The grid of the proof at the largest numbers finds few of the
/// trades that burn the most: they lie where the numbers the program's
/// arithmetic handles are near the most a balance holds, between the
/// grid's points. A climb finds them: from the closest trade of the
/// grid, it changes one of the virtual reserves of the coin and of the
/// quote, the supply and the size at a time, and keeps a state where the
/// trade comes as close or closer, on states a chain can hold only: the
/// coin's supply at least what the curve holds of it and what a sale
/// sells; on a curve quoted in SOL, its virtual SOL and a spend no more
/// than 2^60 lamports, more than all the SOL there is; on one quoted in a
/// token, the quote's supply the most a balance holds, and at least what
/// the curve holds of it and a spend. With the grid and the drawing, it
/// set the program's own numbers.
///
/// Each state in [`CLIMBED`] is sent again here, on its curve as the
/// proof at the largest numbers writes it: the trade is held to what a
/// trade is held to, and how far under its leg's number it burnt, the
/// wallets' accounts apart, is pinned. The states that set a number are
/// at the hundred units it carries.
#[test]
fn a_trade_at_a_state_a_climb_ended_on_burns_what_its_leg_declares() {
    let mut curves = std::collections::BTreeMap::new();
    let mut under = Vec::new();
    for &(at, kind, [vt, vq, supply, size]) in &CLIMBED {
        let (name, written, cashback, mayhem) = CLIMBS[at];
        let (case, held, mint, curve, base, quote_side) = curves.entry(at).or_insert_with(|| {
            let mut state = 0x7ad2_u64 ^ ((at as u64) << 8);
            written_for_the_grid(name, written, cashback, mayhem, &mut state)
        });
        let what = format!(
            "{name}{written}, {cashback}, {mayhem}: {kind:?} of {size} on {vt}, {vq}, {supply}"
        );
        // A state a chain can hold. A pinned buy records its actual
        // output, not the exploratory exact-in budget used to pick it.
        let real = (vt / 4) * 3;
        assert!(
            supply >= real && (kind != Kind::Sell || supply - real >= size),
            "{what}: the coin's supply"
        );
        assert!(
            !quote_side.native
                || (vq <= MOST_SOL && (kind != Kind::BuyExactIn || size <= MOST_SOL)),
            "{what}: SOL"
        );
        let mut bench = held.clone();
        assert!(
            write_numbers(&mut bench, curve, base, quote_side, (vt, vq, supply)),
            "{what}"
        );
        if !quote_side.native {
            write(&mut bench, &quote_side.mint, 36, &u64::MAX.to_le_bytes());
            let vault =
                dad_token::pda::ata(curve, &quote_side.token_program, &quote_side.mint).unwrap();
            let holds_of_it = u64::from_le_bytes(
                bench.account(&vault).unwrap().data[64..72]
                    .try_into()
                    .unwrap(),
            );
            assert!(
                kind != Kind::BuyExactIn || holds_of_it.checked_add(size).is_some(),
                "{what}: the quote's supply"
            );
        }
        let pinned = (kind == Kind::Buy).then_some(size);
        let burnt = a_trade(&what, case, &mut bench, mint, kind, size, pinned)
            .unwrap_or_else(|why| panic!("{what}: {why}"))
            .unwrap_or_else(|| panic!("{what}: no price"));
        under.push((at, kind, burnt.under()));
    }
    println!("under the leg's number: {under:?}");
    assert_eq!(
        under,
        [
            (0, Kind::BuyExactIn, 100),
            (0, Kind::Buy, 100),
            (0, Kind::Sell, 100),
            (1, Kind::BuyExactIn, 100),
            (1, Kind::Buy, 100),
            (1, Kind::Sell, 100),
            (2, Kind::BuyExactIn, 278),
            (2, Kind::Buy, 398),
            (2, Kind::Sell, 102),
            (3, Kind::BuyExactIn, 113),
            (3, Kind::Buy, 113),
            (3, Kind::Sell, 100),
            (4, Kind::BuyExactIn, 605),
            (4, Kind::Buy, 885),
            (4, Kind::Sell, 939),
            (5, Kind::BuyExactIn, 1_126),
            (5, Kind::Buy, 1_419),
            (5, Kind::Sell, 1_437),
            (6, Kind::BuyExactIn, 103),
            (6, Kind::Buy, 103),
            (6, Kind::Sell, 103),
            (7, Kind::BuyExactIn, 105),
            (7, Kind::Buy, 105),
            (7, Kind::Sell, 105),
            (8, Kind::BuyExactIn, 475),
            (8, Kind::Buy, 467),
            (8, Kind::Sell, 475),
            (9, Kind::BuyExactIn, 477),
            (9, Kind::Buy, 469),
            (9, Kind::Sell, 477),
            (10, Kind::BuyExactIn, 735),
            (10, Kind::Buy, 735),
            (10, Kind::Sell, 735),
            (11, Kind::BuyExactIn, 608),
            (11, Kind::Buy, 704),
            (11, Kind::Sell, 704),
        ],
        "by curve and instruction: how far under its leg's number a trade burnt"
    );
}

/// **What a leg of `kind` on `pool` declares for the wallets' accounts**
/// ([`dad_token::compute::own_units`]): on each transfer from or to a
/// wallet's account what such an account costs a call at its costliest,
/// a buy moving the coin to the recipient and every transfer of the quote
/// from the trader, two of the first family and four of the second, one
/// less for a mayhem coin; a sale the coin from the trader and the quote
/// once to it; once, where the trade takes from a token account, what the
/// last transfer from it burns more clearing the delegate
/// ([`dad_token::compute::cleared_units`]); and for the program's read of
/// each of the wallets' accounts, the coin's and the quote's in a token,
/// [`dad_token::compute::OWN_READ_UNITS`].
fn wallets_declared(bench: &Bench, pool: &dyn Pool, kind: Kind) -> u32 {
    let pair = pool.pair();
    let on_chain = state(bench, pool);
    let first = on_chain.is_cashback_coin != Some(true);
    let mayhem = on_chain.is_mayhem_mode == Some(true);
    let units = |side: &Side, from: bool| {
        if side.native {
            return 0;
        }
        let mint = bench.account(&side.mint).unwrap();
        compute::own_units(&mint.data, &side.token_program, from).unwrap()
    };
    let quote_transfers = if pair.quote.native {
        0
    } else {
        (if first { 2 } else { 4 }) - u32::from(mayhem)
    };
    let transfers = match kind {
        Kind::Sell => {
            units(&pair.base, true)
                + quote_transfers.min(1) * units(&pair.quote, false)
                + compute::cleared_units(&pair.base.token_program)
        }
        Kind::BuyExactIn | Kind::Buy => {
            let cleared = if pair.quote.native {
                0
            } else {
                compute::cleared_units(&pair.quote.token_program)
            };
            units(&pair.base, false) + quote_transfers * units(&pair.quote, true) + cleared
        }
    };
    transfers + compute::OWN_READ_UNITS * (1 + u32::from(!pair.quote.native))
}

/// **A leg declares what a wallet's own accounts burn, at their
/// costliest.** With the token program's own instructions, signed by the
/// trader ([`Bench::leave_own`]), an owner can make room in its account
/// for every extension an account can take, switch on the guard against
/// a program's call (11) and a memo wanted on what it receives (8), in
/// either order, and off again, approve itself its account's delegate,
/// for all it holds or for exactly what a trade takes, whose last
/// transfer then spends the allowance to nothing and clears the
/// delegate, and make itself its close authority; under SPL Token the
/// delegate and the close authority alone. The trade still runs,
/// each transfer from or to such an account burns more than its mint's
/// number, and the program burns more reading each such account. A leg
/// reads none of the wallets' accounts, and declares for each transfer
/// from or to them what such an account costs a call at its costliest,
/// once for the account it takes from what clearing the delegate costs
/// more, and for each the program's read ([`wallets_declared`]).
///
/// On the curve quoted in SOL, with its coin under Token-2022 and under
/// SPL Token, and on the curves quoted in a token under Token-2022 and in
/// USDC, each of both families, every address at one try, at the state
/// of the grid where a trade of each kind comes closest to its number
/// (both virtual reserves at 2^53, or the quote's at the most a balance
/// holds for a sale of a token-quoted curve, the supply the most a
/// balance holds, the size 2^53): each instruction is sent with the
/// trader's accounts as they are, and at the costliest state, each with
/// the room and its owner its close authority, the account the trade
/// takes from with the memo first and
/// its delegate allowed exactly what the trade takes, the one it pays
/// into with the guard first and its delegate allowed all; and with the
/// two orders the other way round. The trade is held to what a trade is
/// held to; what the accounts made it burn more is no more than its leg
/// declares for them, and that and how far under its number the trade
/// burnt are pinned.
#[test]
fn a_leg_declares_what_a_wallets_own_accounts_burn() {
    let curves: [(&str, bool); 4] = [
        ("pumpfun-sol", false),
        ("pumpfun-sol", true),
        ("pumpfun-token-quote-own-rate", false),
        ("pumpfun-usdc-mayhem", false),
    ];
    // By curve, family (the first: V3), instruction and the extension
    // given first to the account the trade takes from: what the accounts
    // made the trade burn more, what the leg declares for them, and how
    // far under its number it burnt.
    let mut seen = Vec::new();
    for (name, spl_coin) in curves {
        for cashback in [false, true] {
            let mut rng = 0x7ad6_u64;
            let (case, mut held, mint, curve, base, quote_side) = if spl_coin {
                let (case, mut bench, mint, curve) = flagged(name, cashback, false);
                coin_under_spl_token(&mut bench, &curve, &mint);
                let pair = open(&bench, &case).pair();
                let i = inputs_for(&mut rng, &pair.base, &pair.quote, |_| 1);
                let curve = with_inputs(&mut bench, &mint, &pair.base, &pair.quote, &i);
                let base = Side {
                    mint: i.mint,
                    ..pair.base
                };
                (case, bench, i.mint, curve, base, pair.quote)
            } else {
                at_one_try(name, cashback, false, &mut rng)
            };
            let what = format!("{name} (coin under SPL Token {spl_coin}, cashback {cashback})");
            let trader = held.trader;
            a_wallet_at(&mut held, trader, 1 << 63);
            let small = one_size(Kind::BuyExactIn, quote_side.native) / 10;
            a_trade_ran(&what, &case, &mut held, &mint, Kind::BuyExactIn, small)
                .unwrap_or_else(|| panic!("{what}: the wallet's first buy"));
            if !quote_side.native {
                let account =
                    dad_token::pda::ata(&trader, &quote_side.token_program, &quote_side.mint)
                        .unwrap();
                if held.account(&account).is_none() {
                    held.fund(&trader, &quote_side.mint, &quote_side.token_program, 0)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                }
            }
            for kind in KINDS {
                let vq = if kind == Kind::Sell && !quote_side.native {
                    MOST
                } else {
                    1 << 53
                };
                let size = 1 << 53;
                // As made, then the account the trade takes from with
                // the memo first and the one it pays into with the guard
                // first, then the other way round.
                let mut plain: Option<(u64, (i128, i128))> = None;
                for first in [None, Some(8u16), Some(11)] {
                    let on = format!("{what}: {kind:?}, {first:?} first");
                    let mut bench = held.clone();
                    assert!(
                        write_numbers(&mut bench, &curve, &base, &quote_side, (1 << 53, vq, MOST)),
                        "{on}"
                    );
                    let pool = open_mint(&bench, &mint);
                    let pair = pool.pair();
                    let input = if kind == Kind::Sell {
                        pair.base.mint
                    } else {
                        pair.quote.mint
                    };
                    let paid = quote(&bench, &*pool, &input, size, Mode::ExactIn, Walk::WIDEST)
                        .unwrap_or_else(|why| panic!("{on}: {why:?}"));
                    let (mode, amount_in, amount_out) = if kind == Kind::Buy {
                        let want = (paid.amount / 2).max(1);
                        let takes =
                            quote(&bench, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST)
                                .unwrap_or_else(|why| panic!("{on}: {why:?}"));
                        (Mode::ExactOut, takes.amount, want)
                    } else {
                        (Mode::ExactIn, size, paid.amount)
                    };
                    let req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
                    let side = pair.side(&input).unwrap();
                    if !side.native {
                        bench
                            .fund(&trader, &side.mint, &side.token_program, req.max_in())
                            .unwrap_or_else(|why| panic!("{on}: {why}"));
                    }
                    let leg = pool
                        .leg(&req, &bench.chain(), &bench.clock())
                        .unwrap_or_else(|decline| panic!("{on}: {decline}"));
                    if let (Some(first), Some((_, (took, _)))) = (first, plain) {
                        let other = if first == 8 { 11 } else { 8 };
                        let taken = u64::try_from(-took).unwrap();
                        for (account, first, allowed) in [
                            (leg.source, first, taken),
                            (leg.destination, other, u64::MAX),
                        ] {
                            let a_token_account = bench
                                .account(&account)
                                .is_some_and(|held| is_token_program(&held.owner));
                            if a_token_account {
                                bench
                                    .leave_own(&account, first, Some(allowed), true, true)
                                    .unwrap_or_else(|why| panic!("{on}: {why}"));
                            }
                        }
                    }
                    let creations = creations(&bench, &leg);
                    let outcome = bench.run(&leg).unwrap_or_else(|why| panic!("{on}: {why}"));
                    let ran = Ran {
                        leg,
                        outcome,
                        creations,
                    };
                    let moved = |account: &Address, native: bool| {
                        if native {
                            ran.outcome.lamport_delta(account)
                        } else {
                            ran.outcome.token_delta(account)
                        }
                    };
                    let output = pair.other(&input).unwrap();
                    let amounts = (
                        moved(&ran.leg.source, side.native),
                        moved(&ran.leg.destination, output.native),
                    );
                    // The accounts left so make each transfer from or to
                    // them burn more than its mint's number, which the
                    // venue's own check holds where they are as made.
                    if let Some((_, made)) = plain {
                        proof::holds(&bench, &case, &*pool, &req, &ran, (amount_in, amount_out))
                            .unwrap_or_else(|why| panic!("{on}: {why}"));
                        assert_eq!(amounts, made, "{on}: the amounts");
                    } else {
                        holds(&bench, &case, &*pool, &req, &ran, (amount_in, amount_out))
                            .unwrap_or_else(|why| panic!("{on}: {why}"));
                    }
                    let burnt = ran.leg_units();
                    let under = i64::from(ran.leg.compute_units) - i64::try_from(burnt).unwrap();
                    assert!(under >= 0, "{on}: {under}");
                    let Some((as_it_is, _)) = plain else {
                        plain = Some((burnt, amounts));
                        continue;
                    };
                    let more = burnt - as_it_is;
                    let declared = wallets_declared(&bench, &*pool, kind);
                    assert!(more <= u64::from(declared), "{on}: {more} of {declared}");
                    seen.push((
                        name,
                        spl_coin,
                        !cashback,
                        kind,
                        first.unwrap(),
                        more,
                        declared,
                        under,
                    ));
                }
            }
        }
    }
    for row in &seen {
        println!("{row:?}");
    }
    assert_eq!(
        seen,
        [
            (
                "pumpfun-sol",
                false,
                true,
                Kind::BuyExactIn,
                8,
                284,
                298,
                136
            ),
            (
                "pumpfun-sol",
                false,
                true,
                Kind::BuyExactIn,
                11,
                230,
                298,
                190
            ),
            ("pumpfun-sol", false, true, Kind::Buy, 8, 284, 298, 124),
            ("pumpfun-sol", false, true, Kind::Buy, 11, 230, 298, 178),
            ("pumpfun-sol", false, true, Kind::Sell, 8, 349, 363, 123),
            ("pumpfun-sol", false, true, Kind::Sell, 11, 295, 363, 177),
            (
                "pumpfun-sol",
                false,
                false,
                Kind::BuyExactIn,
                8,
                284,
                298,
                138
            ),
            (
                "pumpfun-sol",
                false,
                false,
                Kind::BuyExactIn,
                11,
                230,
                298,
                192
            ),
            ("pumpfun-sol", false, false, Kind::Buy, 8, 284, 298, 126),
            ("pumpfun-sol", false, false, Kind::Buy, 11, 230, 298, 180),
            ("pumpfun-sol", false, false, Kind::Sell, 8, 349, 363, 125),
            ("pumpfun-sol", false, false, Kind::Sell, 11, 295, 363, 179),
            ("pumpfun-sol", true, true, Kind::BuyExactIn, 8, 13, 29, 510),
            ("pumpfun-sol", true, true, Kind::BuyExactIn, 11, 13, 29, 510),
            ("pumpfun-sol", true, true, Kind::Buy, 8, 13, 29, 498),
            ("pumpfun-sol", true, true, Kind::Buy, 11, 13, 29, 498),
            ("pumpfun-sol", true, true, Kind::Sell, 8, 20, 36, 497),
            ("pumpfun-sol", true, true, Kind::Sell, 11, 20, 36, 497),
            ("pumpfun-sol", true, false, Kind::BuyExactIn, 8, 13, 29, 512),
            (
                "pumpfun-sol",
                true,
                false,
                Kind::BuyExactIn,
                11,
                13,
                29,
                512
            ),
            ("pumpfun-sol", true, false, Kind::Buy, 8, 13, 29, 500),
            ("pumpfun-sol", true, false, Kind::Buy, 11, 13, 29, 500),
            ("pumpfun-sol", true, false, Kind::Sell, 8, 20, 36, 499),
            ("pumpfun-sol", true, false, Kind::Sell, 11, 20, 36, 499),
            (
                "pumpfun-token-quote-own-rate",
                false,
                true,
                Kind::BuyExactIn,
                8,
                961,
                987,
                153
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                true,
                Kind::BuyExactIn,
                11,
                799,
                987,
                315
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                true,
                Kind::Buy,
                8,
                961,
                987,
                243
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                true,
                Kind::Buy,
                11,
                799,
                987,
                405
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                true,
                Kind::Sell,
                8,
                633,
                661,
                141
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                true,
                Kind::Sell,
                11,
                525,
                661,
                249
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                false,
                Kind::BuyExactIn,
                8,
                1617,
                1639,
                154
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                false,
                Kind::BuyExactIn,
                11,
                1347,
                1639,
                424
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                false,
                Kind::Buy,
                8,
                1617,
                1639,
                239
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                false,
                Kind::Buy,
                11,
                1347,
                1639,
                509
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                false,
                Kind::Sell,
                8,
                633,
                661,
                141
            ),
            (
                "pumpfun-token-quote-own-rate",
                false,
                false,
                Kind::Sell,
                11,
                525,
                661,
                249
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                true,
                Kind::BuyExactIn,
                8,
                310,
                340,
                784
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                true,
                Kind::BuyExactIn,
                11,
                256,
                340,
                838
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                true,
                Kind::Buy,
                8,
                310,
                340,
                886
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                true,
                Kind::Buy,
                11,
                256,
                340,
                940
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                true,
                Kind::Sell,
                8,
                362,
                392,
                778
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                true,
                Kind::Sell,
                11,
                308,
                392,
                832
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                false,
                Kind::BuyExactIn,
                8,
                322,
                352,
                753
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                false,
                Kind::BuyExactIn,
                11,
                268,
                352,
                807
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                false,
                Kind::Buy,
                8,
                322,
                352,
                855
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                false,
                Kind::Buy,
                11,
                268,
                352,
                909
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                false,
                Kind::Sell,
                8,
                362,
                392,
                747
            ),
            (
                "pumpfun-usdc-mayhem",
                false,
                false,
                Kind::Sell,
                11,
                308,
                392,
                801
            ),
        ],
        "by curve, the coin under SPL Token, family (the first: V3), instruction and the \
         extension given first to the account the trade takes from: what the accounts made \
         the trade burn more, what the leg declares for them, and how far under its number \
         the trade burnt"
    );
}

/// **The creation of the account of a trader's volume is declared by
/// what it meets at the account's address, and by the address's tries.**
/// The program's own instruction creates the account ahead of a wallet's
/// first trade; it derives the account's address, and where lamports are
/// there already it tops them up, allocates and assigns.
///
/// For wallets whose account is at 1, 2 and 5 tries, with the trader
/// paying and with another wallet paying, a first buy is sent where
/// nothing is at the address, where lamports are that are short of the
/// account's rent, and where they cover it. Each is held to what a trade
/// is held to; the creation burns no more than the leg declares for it,
/// and what it burns and what is declared for it, besides the tries, are
/// pinned. Sent again where the account is there, the instruction burns
/// less than any of them. And for a caller that does not hold the
/// account: where the trader pays, its leg carries no creation, and the
/// trade creates it itself for less than the leg declares for it; where
/// another wallet pays, its leg has the payer create it first, and is
/// sent where nothing is at the address, where lamports short of the
/// rent are and where they cover it: the creation burns what it does
/// before a trade, under what the leg declares.
#[test]
fn the_creation_of_the_volume_account_is_declared_by_what_it_meets() {
    let mut state = 0x7ad3_u64;
    let (case, fresh, mint, _, _, _) = at_one_try("pumpfun-sol-206", false, false, &mut state);
    let rent = fresh
        .svm
        .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
    let another = ANOTHER;
    let mut seen: std::collections::BTreeMap<(&str, &str), std::collections::BTreeSet<(u64, u64)>> =
        Default::default();
    let mut there = std::collections::BTreeSet::new();
    let mut not_held_the_trader_pays = std::collections::BTreeSet::new();
    let mut not_held_another_pays = std::collections::BTreeSet::new();
    for a in [1u32, 2, 5] {
        let who = found(&mut state, |who| {
            tries(
                &[program::seed::USER_VOLUME_ACCUMULATOR, who.as_ref()],
                &program::PROGRAM,
            ) == a
        });
        let accumulator = program::user_volume_accumulator(&who).unwrap();
        let its_tries = 1_500 * u64::from(a - 1);
        let on = |payer: Address, lamports: u64| {
            let mut bench = fresh.clone();
            a_wallet_at(&mut bench, who, 100_000_000_000_000);
            (bench.trader, bench.payer) = (who, payer);
            if lamports > 0 {
                a_wallet_at(&mut bench, accumulator, lamports);
            }
            bench
        };
        let size = one_size(Kind::BuyExactIn, true);
        for (pays, payer) in [("the trader", who), ("another wallet", another)] {
            for (meets, lamports) in [
                ("nothing", 0),
                ("lamports short of the rent", 890_880),
                ("lamports that cover the rent", rent),
            ] {
                let what = format!("{a} tries, {pays} paying, {meets} at the address");
                let mut bench = on(payer, lamports);
                let first =
                    a_trade_ran(&what, &case, &mut bench, &mint, Kind::BuyExactIn, size).unwrap();
                let second =
                    a_trade_ran(&what, &case, &mut bench, &mint, Kind::BuyExactIn, size).unwrap();
                assert_eq!(second.creation, None, "{what}");
                let burnt = first
                    .creation
                    .expect("the first trade carries the creation");
                let declared = u64::from(first.declared - second.declared);
                assert!(burnt <= declared, "{what}: burnt {burnt} of {declared}");
                seen.entry((pays, meets))
                    .or_default()
                    .insert((burnt - its_tries, declared - its_tries));
                let again = trade::init_user_volume_accumulator(&payer, &who, &accumulator);
                let outcome = bench.send(std::slice::from_ref(&again)).unwrap();
                there.insert((pays, outcome.units[0] - its_tries));
            }
        }
        // Not held, the trader paying: the leg has the trader create the
        // account first, as another payer would, and declares the most a
        // creation burns.
        for (meets, lamports) in [("nothing", 0), ("lamports short of the rent", 890_880)] {
            let what = format!("{a} tries, the account not held, {meets} at the address");
            let mut bench = on(who, lamports);
            let pool = open_mint(&bench, &mint);
            let req = request(
                &bench,
                &*pool,
                &pool.pair().quote.mint,
                size,
                quote(
                    &bench,
                    &*pool,
                    &pool.pair().quote.mint,
                    size,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .unwrap()
                .amount,
                Mode::ExactIn,
            );
            let leg = pool
                .leg(&req, &Without(bench.chain(), accumulator), &bench.clock())
                .unwrap();
            let init = leg.before.last().unwrap_or_else(|| panic!("{what}"));
            assert_eq!(
                (init.program_id, init.accounts[0].pubkey),
                (program::PROGRAM, who),
                "{what}: the creation is the trader's"
            );
            let creations = creations(&bench, &leg);
            let ran = Ran {
                outcome: bench
                    .run(&leg)
                    .unwrap_or_else(|why| panic!("{what}: {why}")),
                leg,
                creations,
            };
            holds(&bench, &case, &*pool, &req, &ran, (size, req.amount_out))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let units = &ran.outcome.units;
            let burnt = units[units.len() - 2];
            let second =
                a_trade_ran(&what, &case, &mut bench, &mint, Kind::BuyExactIn, size).unwrap();
            assert_eq!(second.creation, None, "{what}");
            let declared = u64::from(ran.leg.compute_units - second.declared);
            assert!(burnt <= declared, "{what}: burnt {burnt} of {declared}");
            not_held_the_trader_pays.insert((meets, burnt - its_tries, declared - its_tries));
        }
        // Not held, another wallet paying: the leg has the payer create
        // the account first, whatever is at its address, and declares
        // the most a creation burns.
        for (meets, lamports) in [
            ("nothing", 0),
            ("lamports short of the rent", 890_880),
            ("lamports that cover the rent", rent),
        ] {
            let what = format!(
                "{a} tries, the account not held, another wallet paying, {meets} at the address"
            );
            let mut bench = on(another, lamports);
            let pool = open_mint(&bench, &mint);
            let input = pool.pair().quote.mint;
            let quoted = quote(&bench, &*pool, &input, size, Mode::ExactIn, Walk::WIDEST)
                .unwrap()
                .amount;
            let req = request(&bench, &*pool, &input, size, quoted, Mode::ExactIn);
            let leg = pool
                .leg(&req, &Without(bench.chain(), accumulator), &bench.clock())
                .unwrap();
            let init = leg.before.last().unwrap_or_else(|| panic!("{what}"));
            assert_eq!(
                (init.program_id, init.accounts[0].pubkey),
                (program::PROGRAM, another),
                "{what}: the creation is the payer's"
            );
            let creations = creations(&bench, &leg);
            let ran = Ran {
                outcome: bench
                    .run(&leg)
                    .unwrap_or_else(|why| panic!("{what}: {why}")),
                leg,
                creations,
            };
            holds(&bench, &case, &*pool, &req, &ran, (size, quoted))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let units = &ran.outcome.units;
            let burnt = units[units.len() - 2];
            let second =
                a_trade_ran(&what, &case, &mut bench, &mint, Kind::BuyExactIn, size).unwrap();
            assert_eq!(second.creation, None, "{what}");
            let declared = u64::from(ran.leg.compute_units - second.declared);
            assert!(burnt <= declared, "{what}: burnt {burnt} of {declared}");
            not_held_another_pays.insert((meets, burnt - its_tries, declared - its_tries));
        }
    }
    println!("{seen:?}\n{there:?}\n{not_held_the_trader_pays:?}\n{not_held_another_pays:?}");
    let seen: Vec<_> = seen
        .iter()
        .map(|((pays, meets), each)| {
            assert_eq!(each.len(), 1, "{pays}, {meets}: {each:?}");
            let (burnt, declared) = *each.iter().next().unwrap();
            (*pays, *meets, burnt, declared)
        })
        .collect();
    // Before a trade: what the creation burnt and what its leg declared
    // for it, besides the tries, the same at 1, 2 and 5 of them. Another
    // wallet's creation is the highest of its kind, and what a leg
    // declares.
    assert_eq!(
        seen,
        [
            (
                "another wallet",
                "lamports short of the rent",
                19_311,
                19_311
            ),
            (
                "another wallet",
                "lamports that cover the rent",
                17_333,
                19_311
            ),
            ("another wallet", "nothing", 15_757, 15_757),
            ("the trader", "lamports short of the rent", 19_132, 19_311),
            ("the trader", "lamports that cover the rent", 17_154, 19_311),
            ("the trader", "nothing", 15_578, 15_757),
        ]
    );
    // On an account that is there it creates nothing, and burns less.
    assert_eq!(
        there.into_iter().collect::<Vec<_>>(),
        [("another wallet", 12_814), ("the trader", 12_632)]
    );
    // Not held, the trader paying: the trader's creation burns what it
    // burns before a trade, and the leg declares the most of them.
    assert_eq!(
        not_held_the_trader_pays.into_iter().collect::<Vec<_>>(),
        [
            ("lamports short of the rent", 19_132, 19_311),
            ("nothing", 15_578, 19_311)
        ]
    );
    // Not held, another wallet paying: the payer's creation burns what it
    // burns before a trade, and the leg declares the most of them, the
    // 19,311 that lamports short of the rent make it burn.
    assert_eq!(
        not_held_another_pays.into_iter().collect::<Vec<_>>(),
        [
            ("lamports short of the rent", 19_311, 19_311),
            ("lamports that cover the rent", 17_333, 19_311),
            ("nothing", 15_757, 19_311)
        ]
    );
}

/// **The account of a trader's volume, created over an address that
/// holds lamports alone, burns what the leg declares for it, at each
/// amount the contract's check probes** (`check::funded`). The check
/// builds the leg of a wallet's first trade, for the trader paying and
/// for another wallet, over the address holding nothing, a lamport, a
/// lamport short of the rent the leg declares there, the rent, and a
/// lamport more, and holds what it declares of rent there and that it
/// declares no less compute than over nothing. Here each of those legs
/// is sent on every recorded curve that trades, with the address so: the
/// trade is held to everything a trade is held to, and the creation the
/// leg sends first burns no more than the leg declares more than where
/// the account is there. A leg declares the creation by what the caller
/// holds at the address, 15,757 units where nothing is and 19,311 where
/// lamports are, and 1,500 for each try past the first.
#[test]
fn the_volume_accumulator_burns_what_its_leg_declares_at_what_the_check_probes() {
    let mut held = (0, 0);
    let mut curves = Vec::new();
    let mut room: std::collections::BTreeMap<(&str, &str), (i64, i64)> =
        std::collections::BTreeMap::new();
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let trader = fresh.trader;
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        assert!(fresh.account(&accumulator).is_none(), "{name}");
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        let amount = 1_000_000;
        let Some((input, quoted)) =
            [pair.quote.mint, pair.base.mint]
                .into_iter()
                .find_map(|input| {
                    quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .ok()
                        .map(|quoted| (input, quoted))
                })
        else {
            continue;
        };
        curves.push(name.clone());
        let req = request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        let found = check::funded(&*pool, &req, &ANOTHER, &fresh.chain(), &fresh.clock())
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        held = (held.0 + found.addresses, held.1 + found.created);
        for (who, payer) in [("the trader", trader), ("another wallet", ANOTHER)] {
            for (state, lamports) in [
                ("nothing", 0),
                ("short of the rent", 1),
                ("short of the rent", rent - 1),
                ("the rent", rent),
                ("the rent", rent + 1),
            ] {
                let what = format!("{name}: {who} paying, {lamports} lamports at the account");
                let mut bench = fresh.clone();
                bench.payer = payer;
                let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                // What the leg declares where the account is there.
                let mut there = bench.clone();
                let made = solana_account::Account {
                    lamports: rent,
                    data: vec![0; ACCUMULATOR_LEN],
                    owner: program::PROGRAM,
                    executable: false,
                    rent_epoch: u64::MAX,
                };
                there.svm.set_account(accumulator, made).unwrap();
                let trade_alone = pool
                    .leg(&req, &there.chain(), &there.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .compute_units;
                if lamports > 0 {
                    a_wallet_at(&mut bench, accumulator, lamports);
                }
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                let init = trade::init_user_volume_accumulator(&payer, &trader, &accumulator);
                let at = ran
                    .leg
                    .before
                    .iter()
                    .position(|ix| *ix == init)
                    .unwrap_or_else(|| panic!("{what}: the creation first"));
                let burnt = ran.outcome.units[1 + ran.creations.len() + at];
                let declared = ran.leg.compute_units - trade_alone;
                let under = i64::from(declared) - i64::try_from(burnt).unwrap();
                assert!(under >= 0, "{what}: burnt {burnt} of {declared}");
                let entry = room.entry((who, state)).or_insert((i64::MAX, i64::MIN));
                *entry = (entry.0.min(under), entry.1.max(under));
            }
        }
    }
    println!(
        "curves: {curves:?}; held by the check: {held:?}; under the number, by payer and \
         state: {room:?}"
    );
    // Every recorded curve but the one that is complete.
    assert_eq!(
        curves,
        [
            "pumpfun-cashback",
            "pumpfun-creation-slot",
            "pumpfun-mayhem",
            "pumpfun-mayhem-empty",
            "pumpfun-sol",
            "pumpfun-sol-206",
            "pumpfun-sol-late",
            "pumpfun-token-quote",
            "pumpfun-token-quote-empty",
            "pumpfun-token-quote-own-rate",
            "pumpfun-usdc-mayhem",
        ],
        "the curves that trade"
    );
    // The check holds, on the nine curves, every address each leg of the
    // two payers names writable where nothing a program made is: the
    // account of the volume among them, for each payer, a creation.
    assert_eq!(
        held,
        (86, 22),
        "addresses the check held for the two payers, and creations"
    );
    // At each state, every amount alike, and on every curve: another
    // wallet's creation burns what is declared for it, to the unit, the
    // trader's 179 units under it, where lamports cover the rent some two
    // thousand.
    assert_eq!(
        room.into_iter().collect::<Vec<_>>(),
        [
            (("another wallet", "nothing"), (0, 0)),
            (("another wallet", "short of the rent"), (0, 0)),
            (("another wallet", "the rent"), (1_978, 1_978)),
            (("the trader", "nothing"), (179, 179)),
            (("the trader", "short of the rent"), (179, 179)),
            (("the trader", "the rent"), (2_157, 2_157)),
        ],
        "by payer and what is at the address: the least and the most a creation burnt under \
         what its leg declares for it"
    );
}

/// **A trade that brings its curve to its rent, or to its end, burns what
/// its leg declares for it.** The trader paying, the program moves what
/// the curve's account lacks of its rent from the trader, and extends an
/// account of an earlier length first; a buy that takes the curve's last
/// token completes it, and one of the first family on a coin that is not
/// a mayhem one goes on past it.
///
/// On a curve quoted in SOL and one quoted in a token, of each family,
/// every address at one try and the wallet's account of its volume
/// there: the curve as it is, its lamports a lamport short of what it
/// owes, its account cut to 115, 124, 141 and 166 bytes holding the rent
/// of today's length and holding the rent of its own, each with each
/// instruction; then a pinned buy of the curve's last tokens, and buys of
/// a spend past what those cost. Each is held to what a trade is held
/// to, and what it burns and declares more than the same trade on the
/// curve as it is, or than a small buy of it, is pinned.
#[test]
fn a_trade_that_brings_a_curve_to_its_rent_or_to_its_end_burns_what_its_leg_declares() {
    let mut state = 0x7ad4_u64;
    // What a state burnt and declared more, by curve, family and state.
    let mut seen: std::collections::BTreeSet<(&str, bool, String, i64, i64)> = Default::default();
    // The state, without the curve's length or the instruction.
    let class = |on: &str| -> String {
        let on = on
            .split(", Buy")
            .next()
            .unwrap()
            .split(", Sell")
            .next()
            .unwrap();
        match on.strip_prefix("cut to ") {
            Some(rest) => format!("cut,{}", rest.split_once(',').unwrap().1),
            None => on.to_string(),
        }
    };
    for (name, cashback) in [
        ("pumpfun-sol", false),
        ("pumpfun-sol", true),
        ("pumpfun-token-quote-own-rate", false),
        ("pumpfun-token-quote-own-rate", true),
    ] {
        let (case, mut warm, mint, curve, _, quote_side) =
            at_one_try(name, cashback, false, &mut state);
        let what = format!("{name}, {cashback}");
        let small = one_size(Kind::BuyExactIn, quote_side.native);
        a_trade_ran(&what, &case, &mut warm, &mint, Kind::BuyExactIn, small).unwrap();
        let full = warm.account(&curve).unwrap();
        let rent = |len: usize| warm.svm.minimum_balance_for_rent_exemption(len);
        let owed = full.lamports - rent(full.data.len());
        let mut states = vec![("short of a lamport".to_string(), {
            let mut b = warm.clone();
            let mut a = full.clone();
            a.lamports -= 1;
            b.svm.set_account(curve, a).unwrap();
            b
        })];
        for len in [115usize, 124, 141, 166] {
            for (holds_what, lamports) in
                [("today's", rent(BondingCurve::LEN)), ("its own", rent(len))]
            {
                let mut b = warm.clone();
                let mut a = full.clone();
                a.data.truncate(len);
                a.lamports = owed + lamports;
                b.svm.set_account(curve, a).unwrap();
                states.push((format!("cut to {len}, the rent of {holds_what} length"), b));
            }
        }
        let plain: Vec<Burnt> = KINDS
            .iter()
            .map(|kind| {
                let mut b = warm.clone();
                a_trade_ran(
                    &what,
                    &case,
                    &mut b,
                    &mint,
                    *kind,
                    one_size(*kind, quote_side.native),
                )
                .unwrap()
            })
            .collect();
        for (on, bench) in &states {
            for (kind, as_it_is) in KINDS.iter().zip(&plain) {
                let mut b = bench.clone();
                let on = format!("{what}: {on}, {kind:?}");
                let burnt = a_trade_ran(
                    &on,
                    &case,
                    &mut b,
                    &mint,
                    *kind,
                    one_size(*kind, quote_side.native),
                )
                .unwrap();
                assert_eq!(
                    b.account(&curve).unwrap().data.len(),
                    BondingCurve::LEN,
                    "{on}"
                );
                seen.insert((
                    name,
                    cashback,
                    on.split(": ").nth(1).unwrap().to_string(),
                    i64::try_from(burnt.leg).unwrap() - i64::try_from(as_it_is.leg).unwrap(),
                    i64::from(burnt.declared) - i64::from(as_it_is.declared),
                ));
            }
        }
        // The end of the curve.
        let real = BondingCurve::decode(&full.data)
            .unwrap()
            .real_token_reserves;
        let small_buy = |kind: Kind| plain[usize::from(kind == Kind::Buy)];
        let mut b = warm.clone();
        let on = format!("{what}: a pinned buy of its last tokens");
        let burnt = a_trade(&on, &case, &mut b, &mint, Kind::Buy, 0, Some(real))
            .unwrap_or_else(|why| panic!("{on}: {why}"))
            .unwrap();
        assert!(
            BondingCurve::decode(&b.account(&curve).unwrap().data)
                .unwrap()
                .complete
        );
        seen.insert((
            name,
            cashback,
            "a pinned buy of its last tokens".into(),
            i64::try_from(burnt.leg).unwrap() - i64::try_from(small_buy(Kind::Buy).leg).unwrap(),
            i64::from(burnt.declared) - i64::from(small_buy(Kind::Buy).declared),
        ));
        if !cashback {
            let pool = open_mint(&warm, &mint);
            let cost = quote(
                &warm,
                &*pool,
                &quote_side.mint,
                real,
                Mode::ExactOut,
                Walk::WIDEST,
            )
            .unwrap()
            .amount;
            for spend in [cost + cost / 100, cost * 10, cost * 1_000] {
                let mut b = warm.clone();
                let trader = b.trader;
                a_wallet_at(&mut b, trader, 1 << 62);
                let on = format!("{what}: a buy of {spend}, past the curve");
                let burnt =
                    a_trade_ran(&on, &case, &mut b, &mint, Kind::BuyExactIn, spend).unwrap();
                seen.insert((
                    name,
                    cashback,
                    "a buy past the curve".into(),
                    i64::try_from(burnt.leg).unwrap()
                        - i64::try_from(small_buy(Kind::BuyExactIn).leg).unwrap(),
                    i64::from(burnt.declared) - i64::from(small_buy(Kind::BuyExactIn).declared),
                ));
            }
        }
    }
    for line in &seen {
        println!("{line:?}");
    }
    // By state: the least and the most a trade burnt more than the same
    // trade on the curve as it is, or than a small buy of it, and the
    // least and the most its leg declared more.
    let mut by_class: std::collections::BTreeMap<String, (i64, i64, i64, i64)> = Default::default();
    for (_, _, on, burnt, declared) in &seen {
        let entry = by_class
            .entry(class(on))
            .or_insert((i64::MAX, i64::MIN, i64::MAX, i64::MIN));
        *entry = (
            entry.0.min(*burnt),
            entry.1.max(*burnt),
            entry.2.min(*declared),
            entry.3.max(*declared),
        );
    }
    let by_class: Vec<_> = by_class.iter().map(|(on, n)| (on.as_str(), *n)).collect();
    // Moving the rent burns 1,975 units and extending an account 10 at the
    // most, and a leg declares each where the module counts the curve
    // lacking or short; an account cut short burns less than one of
    // today's length where nothing is moved. Completing burns 5,654 at the
    // most, which a leg declares where the buy stops there, and 17,968
    // where it may go on past, which a buy past the curve burns 100 under.
    assert_eq!(
        by_class,
        [
            ("a buy past the curve", (17_661, 17_875, 17_968, 17_968)),
            (
                "a pinned buy of its last tokens",
                (5_633, 5_652, 5_654, 17_968)
            ),
            ("cut, the rent of its own length", (-206, 1_985, 10, 1_985)),
            ("cut, the rent of today's length", (-213, 10, 10, 10)),
            ("short of a lamport", (1_975, 1_975, 1_975, 1_975)),
        ],
        "by state: what a trade burnt more, least and most, and what its leg declared more"
    );
}

/// The creation-slot tax written into the bench's `Global`, in basis
/// points: the chain's is 0 until Pump turns it on.
const TAX_BPS: u64 = 250;

/// **A trade `curve` of `case` makes for the bench's trader, quoted for
/// that wallet** (`Curve::quote_for`), at zero slippage: refused asked
/// an atom past what it was quoted, and held to the quote and to what
/// every swap is held to. The quote for the wallet, the quote of no
/// wallet, and what ran.
fn a_trade_for_the_trader(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> (dad_venue::Quoted, dad_venue::Quoted, Ran) {
    let (_, mint) = curve_of(case);
    let at = MODULE.derive(&mint).pop().unwrap();
    let curve = dad_venue_pumpfun::open_curve(&at, &bench.chain())
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let (chain, clock) = (bench.chain(), bench.clock());
    let q = Query {
        accounts: &chain,
        clock: &clock,
        input: *input,
        amount,
        mode,
        walk: Walk::WIDEST,
    };
    let for_the_trader = curve
        .quote_for(&q, &bench.trader)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let of_no_wallet = curve
        .quote(&q)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, for_the_trader.amount),
        Mode::ExactOut => (for_the_trader.amount, amount),
    };
    let req = request(bench, &curve, input, amount_in, amount_out, mode);
    one_atom_short(bench, &curve, &req, past_its_limit(&curve, &req))
        .unwrap_or_else(|why| panic!("{what}: one atom past: {why}"));
    let ran = swap(bench, &curve, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", for_the_trader.amount));
    holds(bench, case, &curve, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    (for_the_trader, of_no_wallet, ran)
}

/// **A trade in its coin's creation slot pays the tax, but the exempt
/// creator's, to the atom.** On the curve created at 206 bytes
/// (`pumpfun-sol-206`), with the tax of the bench's `Global` written to
/// 250 basis points and the curve's slot of creation written to the
/// bench's slot or to the one before: a buy of a pinned spend, a pinned
/// buy and a sale of what the buy bought, by the bench's trader written
/// as the curve's exempt creator and by the trader with another wallet
/// exempt. Each pays what the module quotes for that wallet to the atom,
/// and is refused asked an atom past it; the program counts on the curve
/// and pays the buyback wallet the fee the quote states. In the creation
/// slot the trader that is not exempt pays the quote of no wallet, the
/// tax in it, and the exempt creator is paid more than it, by as much as
/// the tax is; from the next slot on both pay the quote of no wallet,
/// with no tax, as with the tax at zero.
#[test]
fn a_trade_in_the_creation_slot_pays_the_tax_but_the_exempt_creators() {
    let (_, case, fresh) = recorded("pumpfun-sol-206").remove(0);
    let (curve, mint) = curve_of(&case);
    let slot = fresh.clock().slot;
    let mut bought: Vec<(bool, bool, u64, u64)> = Vec::new();
    for (in_the_slot, exempt) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut bench = fresh.clone();
        write(&mut bench, &program::GLOBAL, 1_096, &TAX_BPS.to_le_bytes());
        let created = if in_the_slot { slot } else { slot - 1 };
        write(&mut bench, &curve, 166, &created.to_le_bytes());
        let who = if exempt { bench.trader } else { ANOTHER };
        write(&mut bench, &curve, 174, who.as_ref());
        let what = format!("in the slot {in_the_slot}, exempt {exempt}");
        let taxed = in_the_slot && !exempt;
        let mut held_before = state(&bench, &*open(&bench, &case));
        for (input, amount, mode) in [
            (WRAPPED_SOL_MINT, 1_000_000_000, Mode::ExactIn),
            (WRAPPED_SOL_MINT, 30_000_000_000_000, Mode::ExactOut),
            (mint, 20_000_000_000_000, Mode::ExactIn),
        ] {
            let what = format!("{what}: {input} {amount} {mode:?}");
            let (for_it, of_none, ran) =
                a_trade_for_the_trader(&what, &case, &mut bench, &input, amount, mode);
            let held_after = state(&bench, &*open(&bench, &case));
            // The fee the quote states is what the program counted on the
            // curve and paid the buyback wallet.
            assert_eq!(
                charged(&held_before, &held_after, &ran, true),
                i128::from(for_it.fee_amount),
                "{what}: the fee"
            );
            held_before = held_after;
            if in_the_slot && exempt {
                // Paid more than the quote of no wallet, which carries the
                // tax: a buy more tokens or for less, a sale more SOL.
                assert!(for_it.fee_amount < of_none.fee_amount, "{what}");
                match mode {
                    Mode::ExactIn => assert!(for_it.amount > of_none.amount, "{what}"),
                    Mode::ExactOut => assert!(for_it.amount < of_none.amount, "{what}"),
                }
            } else {
                assert_eq!(for_it, of_none, "{what}");
            }
            bought.push((taxed, in_the_slot, for_it.amount, for_it.fee_amount));
        }
    }
    // The trades no tax was charged on are one another's, in and after
    // the slot: the exempt creator in its slot is charged as everyone is
    // after it.
    let untaxed: Vec<_> = bought
        .iter()
        .filter(|(taxed, ..)| !taxed)
        .map(|(_, _, amount, fee)| (*amount, *fee))
        .collect();
    assert_eq!(untaxed.len(), 9);
    for three in untaxed.chunks(3) {
        assert_eq!(three, &untaxed[..3]);
    }
    let taxed: Vec<_> = bought.iter().filter(|(taxed, ..)| *taxed).collect();
    assert_eq!(taxed.len(), 3);
    for ((_, _, amount, fee), (base_amount, base_fee)) in taxed.iter().zip(&untaxed[..3]) {
        assert!(fee > base_fee, "{fee} {base_fee}");
        assert_ne!(amount, base_amount);
    }

    // A curve of 166 bytes was created before the tax and is never
    // charged it: with the tax written, its trades at the bench's slot
    // pay the quote of no wallet, as with none, and its account is
    // grown to 206 bytes by the first.
    let (_, case, fresh) = recorded("pumpfun-sol").remove(0);
    let (curve, mint) = curve_of(&case);
    assert_eq!(fresh.account(&curve).unwrap().data.len(), 166);
    let mut taxed = fresh.clone();
    write(&mut taxed, &program::GLOBAL, 1_096, &TAX_BPS.to_le_bytes());
    let mut untaxed = fresh;
    for (input, amount, mode) in [
        (WRAPPED_SOL_MINT, 1_000_000_000, Mode::ExactIn),
        (WRAPPED_SOL_MINT, 30_000_000_000_000, Mode::ExactOut),
        (mint, 20_000_000_000_000, Mode::ExactIn),
    ] {
        let what = format!("pumpfun-sol: {input} {amount} {mode:?}");
        let (with_the_tax, of_none, _) =
            a_trade_for_the_trader(&what, &case, &mut taxed, &input, amount, mode);
        let (without, _, _) =
            a_trade_for_the_trader(&what, &case, &mut untaxed, &input, amount, mode);
        assert_eq!(with_the_tax, of_none, "{what}");
        assert_eq!(with_the_tax, without, "{what}");
        assert_eq!(taxed.account(&curve).unwrap().data.len(), 206);
    }
}

/// The program can leave a virtual reserve at u64::MAX but not one atom
/// above. Run the same instruction against both states (the trade itself
/// fits the wallet and the real reserves).
#[test]
fn a_trade_whose_reserve_update_overflows_has_no_quote() {
    for cashback in [false, true] {
        let (_, held, mint, curve, base, quote_side) =
            written_for_the_grid("pumpfun-sol", "", cashback, false, &mut 0x7ad2);
        let candidate = MODULE.derive(&mint)[0];
        let reference = MODULE.open(&candidate, &held.chain()).unwrap();
        let spend = 1_000_000_000;
        let ref_quote = quote(
            &held,
            &*reference,
            &quote_side.mint,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let net = spend - ref_quote.fee_amount;
        for (kind, input, mode, size, vt, vq) in [
            (
                Kind::BuyExactIn,
                quote_side.mint,
                Mode::ExactIn,
                spend,
                1 << 50,
                u64::MAX - net,
            ),
            (
                Kind::Buy,
                quote_side.mint,
                Mode::ExactOut,
                1,
                (1 << 30) + 1,
                u64::MAX - ((1 << 34) - 15),
            ),
            (
                Kind::Sell,
                base.mint,
                Mode::ExactIn,
                1 << 54,
                u64::MAX - (1 << 54),
                1 << 55,
            ),
        ] {
            let what = format!("{kind:?}, cashback {cashback}");
            let mut inside = held.clone();
            assert!(write_numbers(
                &mut inside,
                &curve,
                &base,
                &quote_side,
                (vt, vq, if kind == Kind::Sell { u64::MAX } else { vt })
            ));
            let pool = MODULE.open(&candidate, &inside.chain()).unwrap();
            let priced = quote(&inside, &*pool, &input, size, mode, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let req = match mode {
                Mode::ExactIn => request(&inside, &*pool, &input, size, priced.amount, mode),
                Mode::ExactOut => request(&inside, &*pool, &input, priced.amount, size, mode),
            };
            let ran = swap(&mut inside, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{what}: inside: {why}"));
            let after = state(&inside, &*pool);
            assert_eq!(
                if kind == Kind::Sell {
                    after.virtual_token_reserves
                } else {
                    after.virtual_quote_reserves
                },
                u64::MAX,
                "{what}"
            );

            let mut past = held.clone();
            let vt = vt + u64::from(kind == Kind::Sell);
            let vq = vq + u64::from(kind != Kind::Sell);
            assert!(write_numbers(
                &mut past,
                &curve,
                &base,
                &quote_side,
                (vt, vq, if kind == Kind::Sell { u64::MAX } else { vt })
            ));
            let pool = MODULE.open(&candidate, &past.chain()).unwrap();
            venue_refuses(&past, &*pool, &req, &ran.leg, CANNOT_PAY)
                .unwrap_or_else(|why| panic!("{what}: one atom past: {why}"));
            let priced = quote(&past, &*pool, &input, size, mode, Walk::WIDEST);
            assert!(
                priced.is_err(),
                "{what}: quoted an overflowing trade: {priced:?}"
            );
        }
    }
}

/// Both buy families can leave one atom of the requested spend with
/// the payer: the quote is that of the spend an atom under it, and the
/// module says that the atom may stay.
#[test]
fn a_buy_that_leaves_an_atom_unspent_is_quoted_at_what_the_program_takes() {
    for (name, cashback, written, [vt, vq, supply, spend]) in [
        (
            "pumpfun-sol",
            true,
            "",
            [
                193_638_679_243_221_782,
                603_484_689_221_890_781,
                18_446_465_894_526_623_203,
                36_601_637_350_293_001,
            ],
        ),
        (
            "pumpfun-sol",
            true,
            "the coin under SPL Token",
            [
                4_890_701_650_754_105,
                24_233_222_910_147_316,
                16_404_608_060_073_737_916,
                1_657_623_407_546_926,
            ],
        ),
        (
            "pumpfun-sol",
            false,
            "the coin under SPL Token",
            [
                1_429_106_945_076_545,
                9_043_618_974_896_061,
                16_681_324_580_701_683_538,
                177_566_190_801_076,
            ],
        ),
        (
            "pumpfun-sol",
            true,
            "",
            [
                9_572_362_839_055_313,
                153_457_861_222_934_919,
                2_516_791_386_261_082_441,
                612_524_076_019_876,
            ],
        ),
        ("pumpfun-sol", false, "", [0, 0, 0, 2_026]),
        ("pumpfun-sol", true, "", [0, 0, 0, 2_026]),
        ("pumpfun-token-quote", false, "", [0, 0, 0, 10_196]),
    ] {
        let what = format!("{name}, cashback {cashback}, virtual quote {vq}, spend {spend}");
        let (case, mut bench, mint, curve, base, quote_side) =
            written_for_the_grid(name, written, cashback, false, &mut 0x7ad2);
        if vt != 0 {
            assert!(
                write_numbers(&mut bench, &curve, &base, &quote_side, (vt, vq, supply)),
                "{what}"
            );
        }
        let pool = MODULE
            .open(&MODULE.derive(&mint)[0], &bench.chain())
            .unwrap();
        let input = quote_side.mint;
        let exact = quote(
            &bench,
            &*pool,
            &input,
            spend - 1,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let req = request(
            &bench,
            &*pool,
            &input,
            spend - 1,
            exact.amount,
            Mode::ExactIn,
        );
        let before = state(&bench, &*pool).real_quote_reserves;
        // Bypass the quote with an instruction sized one lamport higher.
        let mut run = bench.clone();
        let ran = with_input(&mut run, &*pool, &req, spend).unwrap();
        proof::holds(&run, &case, &*pool, &req, &ran, (spend - 1, exact.amount))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        if !quote_side.native {
            assert_eq!(
                -ran.outcome.token_delta(&ran.leg.source),
                i128::from(spend - 1),
                "{what}"
            );
        }
        let net = state(&run, &*pool).real_quote_reserves - before;
        assert_eq!(spend - 1 - net, exact.fee_amount, "{what}");
        assert_eq!(
            quote(&bench, &*pool, &input, spend, Mode::ExactIn, Walk::WIDEST),
            Ok(exact),
            "{what}"
        );
        assert_eq!(
            [spend - 1, spend].map(|spend| left_of(&bench, &*pool, spend)),
            [0, 1],
            "{what}"
        );
    }
}

#[test]
fn a_buy_that_migrates_leaves_the_atom_of_its_second_part() {
    let (case, mut bench, mint, _, _, quote_side) =
        written_for_the_grid("pumpfun-sol-late", "", false, false, &mut 0x7ad2);
    let pool = MODULE
        .open(&MODULE.derive(&mint)[0], &bench.chain())
        .unwrap();
    let input = quote_side.mint;
    let left = state(&bench, &*pool).real_token_reserves;
    let last = quote(&bench, &*pool, &input, left, Mode::ExactOut, Walk::WIDEST).unwrap();
    // The remaining part pays a net of 2 SOL plus 125 bps. Its next
    // lamport is not charged, even though the instruction accepts it.
    let spent = last.amount + 2_025_000_000;
    let exact = quote(&bench, &*pool, &input, spent, Mode::ExactIn, Walk::WIDEST).unwrap();
    assert!(exact.amount > left);
    let req = request(&bench, &*pool, &input, spent, exact.amount, Mode::ExactIn);
    let short = quote(
        &bench,
        &*pool,
        &input,
        spent + 1,
        Mode::ExactIn,
        Walk::WIDEST,
    );
    let left = [spent, spent + 1].map(|spend| left_of(&bench, &*pool, spend));
    let ran = with_input(&mut bench, &*pool, &req, spent + 1).unwrap();
    proof::holds(&bench, &case, &*pool, &req, &ran, (spent, exact.amount)).unwrap();
    assert_eq!((short, left), (Ok(exact), [0, 1]));
}
