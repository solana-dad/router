//! **The Meteora DBC module against the dynamic bonding curve program.**
//!
//! Every recorded curve (quoted in wrapped SOL and in other tokens, with
//! its fee taken in the quote and in what it pays out, flat fees and
//! schedules in slots and in seconds, a dynamic fee, a coin under
//! Token-2022, one segment and sixteen, a curve an atom of price from its
//! migration, and curves that migrated) is opened by the module from the
//! bench's accounts. The module quotes, builds, and the program runs what
//! it built with a slippage of zero: a quote one atom above what the
//! program pays reverts, one atom below fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    creations, holds, is_an_error_of, is_the_venues, names, one_atom_short, quote, recorded,
    request, short_by_an_atom, swap, swap_alone, to_create, unaccounted, venue_refuses, with_input,
    Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::TOKEN_2022_PROGRAM;
use dad_venue::{
    check, Address, Candidate, Decline, Instruction, Leg, Mode, Pool, Query, Refusal, Role,
    TokenAccount, Venue, Walk,
};
use dad_venue_meteora_dbc::accounts::{Fees, PoolConfig, Terms, VirtualPool};
use dad_venue_meteora_dbc::price::{excluded_fee, included_fee, Shares, Swap};
use dad_venue_meteora_dbc::trade::{self, Amounts};
use dad_venue_meteora_dbc::{program, DbcPool, MODULE};

const CASES: &str = "meteora-dbc-";

/// The program's own errors, by their numbers and the names its log gives
/// them: an output under its minimum or an input over its maximum
/// (`ExceededSlippage`); a sum or a difference out of range
/// (`MathOverflow`); a curve that has taken the quote it migrates at
/// (`PoolIsCompleted`); an input the curve cannot take whole, or an
/// output it cannot give (`InsufficientLiquidity`); and an account the
/// instruction names read-only that the swap writes (`ConstraintMut`, of
/// the framework the program is written in).
const EXCEEDED_SLIPPAGE: u32 = 6_002;
const MATH_OVERFLOW: u32 = 6_000;
const POOL_IS_COMPLETED: u32 = 6_013;
const INSUFFICIENT_LIQUIDITY: u32 = 6_033;
const NOT_MUTABLE: u32 = 2_000;
/// And a curve of the other kind sent the instruction of this one
/// (`PoolTypeMismatch`).
const POOL_TYPE_MISMATCH: u32 = 6_076;

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a curve is asked for, each way: from an atom to twenty
/// thousand SOL or twenty trillion atoms of a coin, past what any
/// recorded curve takes, and half of the most a balance can be, which is
/// as much as the bench's wallet can be given of wrapped SOL.
const LADDER: [u64; 9] = [
    1,
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
    20_000_000_000_000,
    u64::MAX / 2,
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

/// The case's curve, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The case's curve as the module's own type.
fn typed(bench: &Bench, case: &Case) -> DbcPool {
    let key = pool_of(case);
    DbcPool::at(key, &bench.chain()).unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

fn state(bench: &Bench, key: &Address) -> VirtualPool {
    VirtualPool::decode(&bench.account(key).unwrap().data).unwrap()
}

/// The balance of a token account of the bench.
fn balance(bench: &Bench, key: &Address) -> u64 {
    dad_token::account::balance(&bench.chain(), key).unwrap()
}

/// `true` for a case whose curve trades: one a swap is quoted on.
fn trades(bench: &Bench, case: &Case) -> bool {
    let pool = typed(bench, case);
    pool.state().quote_reserve < pool.config().migration_quote_threshold
}

fn query<'a>(
    chain: &'a dad_conformance::Chain<'a>,
    clock: &'a dad_venue::Clock,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Query<'a> {
    Query {
        accounts: chain,
        clock,
        input: *input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

/// What a curve holds of a token's fees and has ever charged in it, as
/// five numbers.
fn counters(fees: &Fees) -> [i128; 5] {
    [
        fees.protocol,
        fees.partner,
        fees.creator,
        fees.total_protocol,
        fees.total_trading,
    ]
    .map(i128::from)
}

/// **The fee a swap was charged, as the curve's own account and vaults
/// show it**, held to `fee` of `fee_mint`, a swap that names no referral:
///
/// - the counters of the token the fee is in moved by the fee's shares:
///   the protocol's fifth, and the rest between the creator and the
///   partner as the config says; the two totals by the protocol's and by
///   the two others'; and the counters of the other token did not move;
/// - the vault of that token moved by what the trader sent or received,
///   what the curve tracks of it by what priced the swap, and what is
///   between the two is the fee, which stays in the vault.
fn fee_is_shown(
    what: &str,
    bench: &Bench,
    before: (&VirtualPool, u64, u64),
    config: &PoolConfig,
    fee: u64,
    fee_in_base: bool,
) {
    let (old, base_vault, quote_vault) = before;
    let new = state(bench, &pool_key(bench, old));
    let shares = Shares::of(fee, false, config.creator_trading_fee_percentage)
        .unwrap_or_else(|| panic!("{what}: the fee has no shares"));
    assert_eq!(shares.referral, 0, "{what}");
    assert_eq!(
        shares.protocol + shares.partner + shares.creator,
        fee,
        "{what}: the shares add up to the fee"
    );
    let moved = |new: &Fees, old: &Fees| -> [i128; 5] {
        let (new, old) = (counters(new), counters(old));
        core::array::from_fn(|i| new[i] - old[i])
    };
    let expected = [
        shares.protocol,
        shares.partner,
        shares.creator,
        shares.protocol,
        shares.trading(),
    ]
    .map(i128::from);
    let (in_fee_token, in_the_other) = if fee_in_base {
        (
            moved(&new.base_fees, &old.base_fees),
            moved(&new.quote_fees, &old.quote_fees),
        )
    } else {
        (
            moved(&new.quote_fees, &old.quote_fees),
            moved(&new.base_fees, &old.base_fees),
        )
    };
    assert_eq!(in_fee_token, expected, "{what}: the fee's counters");
    assert_eq!(in_the_other, [0; 5], "{what}: the other token's counters");
    let (vault, tracked) = if fee_in_base {
        (
            i128::from(balance(bench, &old.base_vault)) - i128::from(base_vault),
            i128::from(new.base_reserve) - i128::from(old.base_reserve),
        )
    } else {
        (
            i128::from(balance(bench, &old.quote_vault)) - i128::from(quote_vault),
            i128::from(new.quote_reserve) - i128::from(old.quote_reserve),
        )
    };
    assert_eq!(
        vault - tracked,
        i128::from(fee),
        "{what}: what stays in the vault"
    );
}

/// The curve a state is of, on the bench: the one account that holds it.
fn pool_key(bench: &Bench, of: &VirtualPool) -> Address {
    program::pool(&of.config, &of.base_mint, &quote_mint(bench, of)).unwrap()
}

fn quote_mint(bench: &Bench, of: &VirtualPool) -> Address {
    PoolConfig::decode(&bench.account(&of.config).unwrap().data)
        .unwrap()
        .quote_mint
}

/// What a swap did, held to its quote and to what every swap is held to.
struct Done {
    received: u64,
    paid: u64,
    units: u64,
    declared: u32,
}

/// **A swap at zero slippage, held to the module's quote**: with the
/// input pinned the destination receives the quote to the atom and the
/// source loses the amount; with the output pinned the destination
/// receives the amount and the source loses the quote. The limit the leg
/// wrote is the request's; the fee the quote states is the one the
/// curve's account and vaults show; the curve the swap leaves is the one
/// the module said it would leave, field by field, and opens again as
/// itself; the leg declares no less compute than its instruction burnt;
/// and everything a swap is held to holds.
fn held(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Done {
    let pool = open(bench, case);
    let own = typed(bench, case);
    let key = pool.key();
    let pair = pool.pair();
    let what = format!("{name}: {amount} of {input}, {mode:?}");
    let quoted = quote(bench, &*pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let (also, left) = own
        .after(&query(&bench.chain(), &bench.clock(), input, amount, mode))
        .unwrap_or_else(|refusal| panic!("{what}: the curve after: {refusal}"));
    assert_eq!(also, quoted, "{what}: the quote beside the curve it leaves");
    let req = request(bench, &*pool, input, amount_in, amount_out, mode);
    one_atom_short(bench, &*pool, &req, EXCEEDED_SLIPPAGE)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let on_chain = state(bench, &key);
    let vaults = (
        balance(bench, &on_chain.base_vault),
        balance(bench, &on_chain.quote_vault),
    );
    // Beside the creation of each token account it needs; and alone,
    // where they are all there already, as a caller that holds them
    // sends it.
    let ran = if to_create(
        bench,
        &pool.leg(&req, &bench.chain(), &bench.clock()).unwrap(),
    ) == 0
    {
        swap_alone(bench, &*pool, &req)
    } else {
        swap(bench, &*pool, &req)
    }
    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
    .ran()
    .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, &*pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let received = ran.outcome.token_delta(&ran.leg.destination);
    let paid = -ran.outcome.token_delta(&ran.leg.source);
    assert_eq!(
        (paid, received),
        (i128::from(amount_in), i128::from(amount_out)),
        "{what}: paid and received"
    );
    assert_eq!(
        ran.leg.amount_in_at.is_some(),
        mode == Mode::ExactIn,
        "{what}"
    );
    // The fee, in the token the quote names: one of the curve's two.
    assert!(
        quoted.fee_mint == pair.quote.mint || quoted.fee_mint == pair.base.mint,
        "{what}"
    );
    fee_is_shown(
        &what,
        bench,
        (&on_chain, vaults.0, vaults.1),
        own.config(),
        quoted.fee_amount,
        quoted.fee_mint == pair.base.mint,
    );
    // The curve the swap leaves.
    assert_eq!(
        *left.state(),
        state(bench, &key),
        "{what}: the curve the swap leaves"
    );
    assert_eq!(left, typed(bench, case), "{what}: the curve opened again");
    let again = pool
        .reopen(&bench.chain())
        .expect("a curve answers for itself")
        .unwrap_or_else(|refusal| panic!("{what}: the curve asked again: {refusal}"));
    for probe in [1_000_000, 3_000_000_000] {
        for mint in [pair.quote.mint, pair.base.mint] {
            assert_eq!(
                quote(bench, &*again, &mint, probe, Mode::ExactIn, Walk::WIDEST),
                left.quote(&query(
                    &bench.chain(),
                    &bench.clock(),
                    &mint,
                    probe,
                    Mode::ExactIn
                )),
                "{what}: {probe} of {mint} on the curve asked again"
            );
        }
    }
    // What the leg declares covers what its instruction burnt.
    let units = ran.leg_units();
    assert!(
        units <= u64::from(ran.leg.compute_units),
        "{what}: burnt {units}, declared {}",
        ran.leg.compute_units
    );
    Done {
        received: received as u64,
        paid: paid as u64,
        units,
        declared: ran.leg.compute_units,
    }
}

/// **A swap the module refuses is one the program refuses**, with its own
/// error `code`: the same swap, built for one atom out, is sent all the
/// same. `None` where the module builds no leg for it either.
fn refused_by_both(
    case: &Case,
    fresh: &Bench,
    input: &Address,
    amount: u64,
    code: u32,
) -> Option<String> {
    let pool = open(fresh, case);
    let mut bench = fresh.clone();
    let req = request(&bench, &*pool, input, amount, 1, Mode::ExactIn);
    let sent = swap(&mut bench, &*pool, &req).ok()?;
    let why = sent
        .outcome
        .err()
        .unwrap_or_else(|| panic!("{input} {amount}: the module refuses and the program ran"));
    assert!(
        is_the_venues(&why, &program::PROGRAM, code),
        "{input} {amount}: not the program's refusal {code}: {why}"
    );
    Some(why)
}

/// The first amount of the ladder the curve prices for `input`, from a
/// million atoms up, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER.into_iter().skip(2).find_map(|amount| {
        quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (amount, quoted.amount))
    })
}

/// Sets the bench's clock to `slot` and `unix_timestamp`.
fn set_clock(bench: &mut Bench, slot: u64, unix_timestamp: i64) {
    let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
    clock.slot = slot;
    clock.unix_timestamp = unix_timestamp;
    bench.svm.set_sysvar(&clock);
}

/// Writes `bytes` into an account of the bench at `at`.
fn write(bench: &mut Bench, key: &Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
}

/// The cases whose curve trades, each on a bench.
fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(_, case, bench)| trades(bench, case))
        .collect()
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
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            if !trades(&fresh, &case) {
                complete += 1;
                continue;
            }
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let req = request(&bench, &*pool, &input, 1_000_000, 1, mode);
                    let leg = pool
                        .leg(&req, &bench.chain(), &bench.clock())
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let keys = names(&leg);
                    named += keys.len();
                    assert_eq!(
                        unaccounted(&case, &bench, keys),
                        [],
                        "{what}: wallet {who}, {mode:?}: named"
                    );
                }
            }
        }
    }
    assert_eq!(
        (read, named, complete),
        (18, 9856, 8),
        "accounts read, accounts named, ways of a curve that does not trade"
    );
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every curve that trades; and where the module has no
/// number, the program refuses the swap: an input of which nothing is
/// left after the fee, or that pays nothing, with its error for a
/// minimum the swap does not pay, and an input the curve cannot take
/// whole with its error for that.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut too_small, mut too_large, mut described) = (0, 0, 0, 0);
    let (mut least, mut most, mut closest) = (u64::MAX, 0, u64::MAX);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        let done = held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                        least = least.min(done.units);
                        most = most.max(done.units);
                        closest = closest.min(u64::from(done.declared) - done.units);
                        println!(
                            "{name}: {amount} of {input}: {} out, burnt {} of {}",
                            done.received, done.units, done.declared
                        );
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        // Why, on numbers: the curve takes a part of the
                        // input and no more, or takes it whole and pays
                        // nothing for it.
                        let own = typed(&fresh, &case);
                        let filled = Swap::at(
                            own.state(),
                            own.config(),
                            &terms(&own),
                            input == pair.quote.mint,
                            &fresh.clock(),
                        )
                        .unwrap_or_else(|refusal| panic!("{name}: {refusal}"))
                        .partial_fill(amount)
                        .unwrap_or_else(|| panic!("{name}: {amount} of {input}: no fill"));
                        let code = if filled.left != 0 {
                            too_large += 1;
                            INSUFFICIENT_LIQUIDITY
                        } else {
                            assert_eq!(filled.sent, 0, "{name}: {amount} of {input}");
                            too_small += 1;
                            EXCEEDED_SLIPPAGE
                        };
                        let why = refused_by_both(&case, &fresh, &input, amount, code)
                            .unwrap_or_else(|| panic!("{name}: {amount} of {input}: no leg"));
                        println!("{name}: {amount} of {input}: refused by both ({why})");
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
        // What the descriptor says of the venue holds on a swap of each
        // side that the curve prices.
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, quoted)) = priced(&fresh, &*pool, &input) else {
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
        (ran_all, too_small, too_large, described),
        (119, 43, 90, 25),
        "swaps to the atom, refused by both for paying nothing, for an input past the curve, ways \
         held to the descriptor"
    );
}

/// **A curve takes an input up to the amount the module says, to the
/// atom.** The largest input the module prices is found by asking it: the
/// program runs it and pays the quote to the atom, and one atom more,
/// which the module refuses, the program refuses with its own error for
/// an input the curve cannot take whole. A buy stops at the price the
/// curve migrates at, a sale at the start price.
#[test]
fn the_last_input_a_curve_takes_is_the_modules_to_the_atom() {
    let (mut edges, mut completed, mut at_start) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let has_price = |amount: u64| {
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_ok()
            };
            assert!(!has_price(u64::MAX), "{name}: {input}");
            // A curve at its start price sells nothing: no sale has a
            // price, and there is no last one.
            let Some((mut last, _)) = priced(&fresh, &*pool, &input) else {
                assert_eq!(input, pair.base.mint, "{name}");
                assert!(own.state().quote_reserve < 100, "{name}");
                at_start += 1;
                continue;
            };
            let mut first_refused = u64::MAX / 2;
            while first_refused - last > 1 {
                let middle = last + (first_refused - last) / 2;
                if has_price(middle) {
                    last = middle;
                } else {
                    first_refused = middle;
                }
            }
            let mut bench = fresh.clone();
            let done = held(&name, &case, &mut bench, &input, last, Mode::ExactIn);
            let why = refused_by_both(&case, &fresh, &input, first_refused, INSUFFICIENT_LIQUIDITY)
                .unwrap_or_else(|| panic!("{name}: no leg for {first_refused} of {input}"));
            // Where the last buy left the curve: at the price it migrates
            // at, or a step of the price under it; and the last sale at
            // the start price.
            let left = state(&bench, &pool.key());
            if input == pair.quote.mint {
                assert!(
                    left.sqrt_price <= own.config().migration_sqrt_price,
                    "{name}: a buy past the migration price"
                );
                if left.quote_reserve >= own.config().migration_quote_threshold {
                    completed += 1;
                }
            } else {
                assert!(
                    left.sqrt_price >= own.config().sqrt_start_price,
                    "{name}: a sale past the start price"
                );
            }
            println!(
                "{name}: {input}: {last} pays {}, {first_refused} is refused by both ({why})",
                done.received
            );
            edges += 1;
        }
    }
    assert_eq!(
        (edges, completed, at_start),
        (25, 14, 3),
        "edges held to the atom, last buys that completed their curve, curves that sell nothing"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, each way: from an atom to nearly all the curve can give that
/// way, which is what it still sells up to its migration for a buy, and
/// the quote it tracks for a sale.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let key = pool.key();
        let pair = pool.pair();
        let on_chain = state(&fresh, &key);
        for (input, most) in [
            (pair.quote.mint, on_chain.base_reserve),
            (pair.base.mint, on_chain.quote_reserve),
        ] {
            for want in [1, most / 1_000_000, most / 1_000, most / 7, most / 2] {
                if want == 0 {
                    continue;
                }
                match quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        let done = held(&name, &case, &mut bench, &input, want, Mode::ExactOut);
                        assert_eq!(done.received, want, "{name}");
                        assert!(done.paid > 0, "{name}");
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        // The program refuses the same output at any
                        // input.
                        let mut bench = fresh.clone();
                        let req =
                            request(&bench, &*pool, &input, u64::MAX / 4, want, Mode::ExactOut);
                        let why = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{name}: {decline}"))
                            .outcome
                            .err()
                            .unwrap_or_else(|| panic!("{name}: the program gave {want} of an output the module refuses"));
                        assert!(is_an_error_of(&why, &program::PROGRAM), "{name}: {why}");
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {want} out for {input}: {other}"),
                }
            }
        }
    }
    assert_eq!(
        (ran_all, refused),
        (117, 11),
        "pinned swaps, refused by both"
    );
}

/// **A leg for another wallet pays that wallet**, each way: the program
/// pays into the token account its instruction names, whoever owns it.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let (mut paid_all, mut no_price) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(
                MODULE.info().pays_another_wallet(&pair, &input),
                "{name}: {input}"
            );
            let what = format!("{name}: {input} for another wallet");
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                no_price += 1;
                continue;
            };
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let (amount_in, amount_out) = match mode {
                    Mode::ExactIn => (amount, pays),
                    Mode::ExactOut => (
                        quote(&fresh, &*pool, &input, pays, mode, Walk::WIDEST)
                            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"))
                            .amount,
                        pays,
                    ),
                };
                let mut bench = fresh.clone();
                let mut req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
                req.recipient = ANOTHER;
                one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount_in, amount_out))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                let paid = ran.outcome.tokens[&ran.leg.destination]
                    .1
                    .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
                assert_eq!(paid.owner, ANOTHER, "{what}: whose account was paid");
                assert_eq!(paid.amount, amount_out, "{what}: what it was paid");
                assert_eq!(
                    -ran.outcome.token_delta(&ran.leg.source),
                    i128::from(amount_in),
                    "{what}: what the trader paid"
                );
                paid_all += 1;
            }
        }
    }
    assert_eq!(
        (paid_all, no_price),
        (50, 3),
        "legs for another wallet, ways with no price"
    );
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's, and the two of them are the
/// only signers. A swap creates nothing and extends nothing: the leg
/// declares no rent and names nothing to run before it, and the trader's
/// lamports do not move.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                no_price += 1;
                continue;
            };
            for (mode, amount) in [(Mode::ExactIn, amount), (Mode::ExactOut, pays)] {
                let mut bench = fresh.clone();
                bench.payer = wallet(3);
                let trader = bench.trader;
                let lamports = bench.account(&trader).unwrap().lamports;
                let req = request(&bench, &*pool, &input, amount, 1, mode);
                let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                assert_eq!((leg.payer_rent, leg.before.len()), (0, 0), "{name}");
                held(&name, &case, &mut bench, &input, amount, mode);
                assert_eq!(
                    bench.account(&trader).unwrap().lamports,
                    lamports,
                    "{name}: the trader's lamports"
                );
                ran_all += 1;
            }
        }
    }
    assert_eq!(
        (ran_all, no_price),
        (50, 3),
        "swaps another wallet paid for, ways with no price"
    );
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program takes, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 10_000_000u64, 3_333_333u64),
            (pair.quote.mint, 1_000_000, 4_000_000),
            (pair.base.mint, 9_000_000_000, 2_000_000_000),
            (pair.base.mint, 1_000_000_000, 5_000_000_000),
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
    assert_eq!(
        (ran_all, no_price),
        (50, 6),
        "legs run with another input, without a price"
    );
}

/// **A leg sent alone is run with the flags its leg gives.** With the
/// wallet's token accounts there before it and nothing beside the leg, an
/// account is writable only where the swap's own instruction says so:
/// each way and in each mode the program runs it and pays the quote to the
/// atom. And the leg names writable nothing the swap does not write: with
/// any one of those accounts named read-only, the swap is refused.
#[test]
fn a_swap_sent_alone_is_run_with_the_flags_its_leg_gives() {
    let (mut ran_all, mut refused, mut no_price) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                no_price += 1;
                continue;
            };
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("{name}: {amount} of {input}, {mode:?}, alone");
                let (amount_in, amount_out) = match mode {
                    Mode::ExactIn => (amount, pays),
                    Mode::ExactOut => {
                        let takes = quote(&fresh, &*pool, &input, pays, mode, Walk::WIDEST)
                            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                        (takes.amount, pays)
                    }
                };
                let mut bench = fresh.clone();
                let req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
                one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let ran = swap_alone(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert!(ran.leg.before.is_empty(), "{what}");
                assert_eq!(ran.created(), 0, "{what}");
                holds(&bench, &case, &*pool, &req, &ran, (amount_in, amount_out))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    (
                        -ran.outcome.token_delta(&ran.leg.source),
                        ran.outcome.token_delta(&ran.leg.destination)
                    ),
                    (i128::from(amount_in), i128::from(amount_out)),
                    "{what}"
                );
                ran_all += 1;
                if mode == Mode::ExactOut {
                    continue;
                }
                // The curve, the wallet's two token accounts and the two
                // vaults: each is written, and none can be named
                // read-only.
                let writable: Vec<Address> = ran
                    .leg
                    .swap
                    .accounts
                    .iter()
                    .filter(|meta| meta.is_writable)
                    .map(|meta| meta.pubkey)
                    .collect();
                assert_eq!(writable.len(), 5, "{what}");
                for account in writable {
                    let mut bench = fresh.clone();
                    let side = pair.side(&input).unwrap();
                    let trader = bench.trader;
                    bench
                        .fund(&trader, &input, &side.token_program, amount_in)
                        .unwrap();
                    bench.create_token_accounts(&ran.leg).unwrap();
                    let mut leg = ran.leg.clone();
                    for meta in leg.swap.accounts.iter_mut() {
                        if meta.pubkey == account {
                            meta.is_writable = false;
                        }
                    }
                    let why = bench
                        .run_alone(&leg)
                        .err()
                        .unwrap_or_else(|| panic!("{what}: the swap ran with {account} read-only"));
                    assert!(
                        is_the_venues(&why, &program::PROGRAM, NOT_MUTABLE),
                        "{what}: {account} read-only: {why}"
                    );
                    refused += 1;
                }
            }
        }
    }
    assert_eq!(
        (ran_all, refused, no_price),
        (50, 125, 3),
        "swaps sent alone, refused with an account read-only, ways with no price"
    );
}

/// The terms of a config, for a proof that prices on numbers.
fn terms(pool: &DbcPool) -> Terms {
    Terms::of(pool.config()).unwrap()
}

/// **A leg written by hand** for the bench's trader on `own`'s curve,
/// from the module's own instruction builder: for a swap the module
/// builds no leg for, sent to see the program refuse it, and for what a
/// leg of the contract does not carry.
fn by_hand(
    bench: &Bench,
    own: &DbcPool,
    buy: bool,
    swap_of: &dyn Fn(&trade::Accounts) -> Instruction,
) -> Leg {
    let pair = own.pair();
    let (gives, receives) = if buy {
        (pair.quote, pair.base)
    } else {
        (pair.base, pair.quote)
    };
    let source = dad_token::pda::ata(&bench.trader, &gives.token_program, &gives.mint).unwrap();
    let destination =
        dad_token::pda::ata(&bench.trader, &receives.token_program, &receives.mint).unwrap();
    let swap = swap_of(&trade::Accounts {
        config: own.state().config,
        pool: own.key(),
        trader: bench.trader,
        input_token_account: source,
        output_token_account: destination,
        base_vault: own.state().base_vault,
        quote_vault: own.state().quote_vault,
        base_mint: pair.base.mint,
        quote_mint: pair.quote.mint,
        base_token_program: pair.base.token_program,
        quote_token_program: pair.quote.token_program,
        referral_token_account: None,
        instructions_sysvar: false,
    });
    let needs = |address: Address, side: &dad_venue::Side| TokenAccount {
        address,
        owner: bench.trader,
        mint: side.mint,
        token_program: side.token_program,
    };
    Leg {
        swap,
        amount_in_at: Some(trade::FIRST_AMOUNT_AT),
        amount_in_mask: None,
        source,
        destination,
        input_token_program: gives.token_program,
        output_token_program: receives.token_program,
        before: Vec::new(),
        token_accounts: vec![needs(source, &gives), needs(destination, &receives)],
        payer_rent: 0,
        rent_ahead: 0,
        compute_units: 200_000,
    }
}

/// Sends `leg` for the bench's trader, who is first given `funds` of the
/// mint that goes in.
fn sent(bench: &mut Bench, own: &DbcPool, buy: bool, funds: u64, leg: Leg) -> Result<Ran, String> {
    let pair = own.pair();
    let side = if buy { pair.quote } else { pair.base };
    let trader = bench.trader;
    bench.fund(&trader, &side.mint, &side.token_program, funds)?;
    let creations = creations(bench, &leg);
    let outcome = bench.run(&leg)?;
    Ok(Ran {
        leg,
        outcome,
        creations,
    })
}

/// **A partial fill takes what the curve can take and leaves the rest
/// with the trader** (`swap2`, mode 1). Given more than the curve takes,
/// each way: the program takes what the module says and pays what it
/// says, to the atom of both, and the fee is the one the curve's
/// accounts show. A buy stops at the price the curve migrates at, which
/// completes it: the curve the program leaves is the one the module
/// said, complete, with no quote, and the program refuses the next swap
/// with its own error for a complete curve. A sale stops at the start
/// price and the curve trades on. The same amount with its input pinned
/// has no quote, and the program refuses it. Given an amount the curve
/// takes whole, a partial fill is the swap of that amount.
#[test]
fn a_partial_fill_takes_what_the_curve_can_and_leaves_the_rest() {
    let (mut completed, mut to_the_start, mut whole, mut nothing) = (0, 0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let key = pool.key();
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            let side = pair.side(&input).unwrap();
            for given in [u64::MAX / 2, 30_000_000_000_000_000] {
                let what = format!("{name}: at most {given} of {input}");
                let chain = fresh.chain();
                let clock = fresh.clock();
                let asked = query(&chain, &clock, &input, given, Mode::ExactIn);
                let (filled, left) = match own.partial_fill(&asked) {
                    Ok(answer) => answer,
                    // A curve with nothing to sell: the program pays
                    // nothing for what it does not take either.
                    Err(Refusal::NoDepth) => {
                        assert!(!buy, "{what}");
                        nothing += 1;
                        continue;
                    }
                    Err(refusal) => panic!("{what}: {refusal}"),
                };
                assert!(filled.partial && filled.amount_in < given, "{what}");
                assert_eq!(pool.quote(&asked), Err(Refusal::NoDepth), "{what}");
                refused_by_both(&case, &fresh, &input, given, INSUFFICIENT_LIQUIDITY)
                    .unwrap_or_else(|| panic!("{what}: no leg"));
                let mut bench = fresh.clone();
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, given)
                    .unwrap();
                let req = request(
                    &bench,
                    &*pool,
                    &input,
                    given,
                    filled.amount_out,
                    Mode::ExactIn,
                );
                let short = own
                    .partial_fill_leg(&short_by_an_atom(&req), &bench.chain(), &bench.clock())
                    .unwrap();
                venue_refuses(&bench, &*pool, &req, &short, EXCEEDED_SLIPPAGE)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let on_chain = state(&bench, &key);
                let vaults = (
                    balance(&bench, &on_chain.base_vault),
                    balance(&bench, &on_chain.quote_vault),
                );
                let leg = own
                    .partial_fill_leg(&req, &bench.chain(), &bench.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                assert_eq!(
                    leg.swap.data[usize::from(trade::MODE_AT)],
                    trade::MODE_PARTIAL_FILL
                );
                let creations = creations(&bench, &leg);
                let outcome = bench
                    .run(&leg)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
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
                    (filled.amount_in, filled.amount_out),
                )
                .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    (
                        -ran.outcome.token_delta(&ran.leg.source),
                        ran.outcome.token_delta(&ran.leg.destination)
                    ),
                    (i128::from(filled.amount_in), i128::from(filled.amount_out)),
                    "{what}: taken and paid"
                );
                assert!(
                    ran.leg_units() <= u64::from(ran.leg.compute_units),
                    "{what}: burnt {}, declared {}",
                    ran.leg_units(),
                    ran.leg.compute_units
                );
                fee_is_shown(
                    &what,
                    &bench,
                    (&on_chain, vaults.0, vaults.1),
                    own.config(),
                    filled.fee_amount,
                    filled.fee_mint == pair.base.mint,
                );
                let after = state(&bench, &key);
                assert_eq!(*left.state(), after, "{what}: the curve the fill leaves");
                assert_eq!(left, typed(&bench, &case), "{what}: the curve opened again");
                if buy {
                    assert!(
                        after.quote_reserve >= own.config().migration_quote_threshold,
                        "{what}"
                    );
                    assert_eq!(
                        after.sqrt_price,
                        own.config().migration_sqrt_price,
                        "{what}"
                    );
                    assert_eq!(
                        after.migration_progress,
                        if own.config().locked_vesting.any() {
                            1
                        } else {
                            2
                        },
                        "{what}: how far the migration is"
                    );
                    // Complete: no quote, no leg, and the leg built before
                    // is refused.
                    let again = open(&bench, &case);
                    for mint in [pair.quote.mint, pair.base.mint] {
                        assert_eq!(
                            quote(
                                &bench,
                                &*again,
                                &mint,
                                1_000_000,
                                Mode::ExactIn,
                                Walk::WIDEST
                            ),
                            Err(Refusal::Inactive("the curve is complete")),
                            "{what}"
                        );
                        let stale = request(&bench, &*pool, &mint, 1_000_000, 1, Mode::ExactIn);
                        assert_eq!(
                            again.leg(&stale, &bench.chain(), &bench.clock()),
                            Err(Decline::Layout("the curve is complete")),
                            "{what}"
                        );
                        let leg = pool.leg(&stale, &fresh.chain(), &fresh.clock()).unwrap();
                        let why = sent(
                            &mut bench.clone(),
                            &own,
                            mint == pair.quote.mint,
                            1_000_000,
                            leg,
                        )
                        .err()
                        .unwrap_or_else(|| panic!("{what}: a complete curve traded"));
                        assert!(
                            is_the_venues(&why, &program::PROGRAM, POOL_IS_COMPLETED),
                            "{what}: {why}"
                        );
                    }
                    completed += 1;
                } else {
                    assert_eq!(after.sqrt_price, own.config().sqrt_start_price, "{what}");
                    assert_eq!(after.migration_progress, 0, "{what}");
                    to_the_start += 1;
                }
            }
            // An amount the curve takes whole: the swap of that amount.
            if let Some((amount, pays)) = priced(&fresh, &*pool, &input) {
                let what = format!("{name}: at most {amount} of {input}, taken whole");
                let chain = fresh.chain();
                let clock = fresh.clock();
                let (filled, left) = own
                    .partial_fill(&query(&chain, &clock, &input, amount, Mode::ExactIn))
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                assert_eq!(
                    (filled.partial, filled.amount_in, filled.amount_out),
                    (false, amount, pays),
                    "{what}"
                );
                let mut bench = fresh.clone();
                let req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
                let leg = own
                    .partial_fill_leg(&req, &bench.chain(), &bench.clock())
                    .unwrap();
                let ran = sent(&mut bench, &own, buy, amount, leg)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, pays))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    (
                        -ran.outcome.token_delta(&ran.leg.source),
                        ran.outcome.token_delta(&ran.leg.destination)
                    ),
                    (i128::from(amount), i128::from(pays)),
                    "{what}"
                );
                assert!(
                    ran.leg_units() <= u64::from(ran.leg.compute_units),
                    "{what}"
                );
                assert_eq!(*left.state(), state(&bench, &key), "{what}");
                whole += 1;
            }
        }
    }
    assert_eq!(
        (completed, to_the_start, whole, nothing),
        (28, 22, 25, 6),
        "buys that completed their curve, sales to the start price, fills taken whole, curves \
         with nothing to sell"
    );
}

/// **A curve that has taken the quote it migrates at has no quote and no
/// leg, and the program refuses its swaps**, each way and in each mode,
/// with its own error for it: the recorded curves that migrated, whose
/// accounts say so (`is_migrated`, the last step of the migration), and
/// a recorded curve written to track exactly the quote it migrates at.
/// One atom under, it trades.
#[test]
fn a_complete_curve_has_no_quote_and_the_program_refuses_its_swaps() {
    let (mut migrated, mut refused, mut written) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let own = typed(&fresh, &case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let complete = !trades(&fresh, &case);
        let mut bench = fresh.clone();
        if complete {
            assert_eq!(
                (own.state().is_migrated, own.state().migration_progress),
                (1, 3),
                "{name}"
            );
            migrated += 1;
        } else {
            // What the curve tracks of the quote, written at the
            // threshold: the program reads nothing else to say so.
            let threshold = own.config().migration_quote_threshold;
            write(&mut bench, &pool.key(), 240, &(threshold - 1).to_le_bytes());
            let under = typed(&bench, &case);
            let chain = bench.chain();
            let clock = bench.clock();
            assert!(
                !matches!(
                    under.quote(&query(&chain, &clock, &pair.quote.mint, 1, Mode::ExactOut)),
                    Err(Refusal::Inactive(_))
                ),
                "{name}: an atom under the threshold"
            );
            write(&mut bench, &pool.key(), 240, &threshold.to_le_bytes());
            written += 1;
        }
        let now = open(&bench, &case);
        let typed_now = typed(&bench, &case);
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("{name}: {input}, {mode:?}");
                assert_eq!(
                    quote(&bench, &*now, &input, 1_000_000, mode, Walk::WIDEST),
                    Err(Refusal::Inactive("the curve is complete")),
                    "{what}"
                );
                let req = request(&bench, &*now, &input, 1_000_000, 1_000_000, mode);
                assert_eq!(
                    now.leg(&req, &bench.chain(), &bench.clock()),
                    Err(Decline::Layout("the curve is complete")),
                    "{what}"
                );
                let amounts = match mode {
                    Mode::ExactIn => Amounts::ExactIn {
                        amount_in: 1_000_000,
                        min_out: 0,
                    },
                    Mode::ExactOut => Amounts::ExactOut {
                        amount_out: 1,
                        max_in: u64::MAX,
                    },
                };
                let leg = by_hand(&bench, &typed_now, buy, &|accounts| {
                    trade::swap2(accounts, amounts)
                });
                let why = sent(&mut bench.clone(), &typed_now, buy, 1_000_000_000, leg)
                    .err()
                    .unwrap_or_else(|| panic!("{what}: a complete curve traded"));
                assert!(
                    is_the_venues(&why, &program::PROGRAM, POOL_IS_COMPLETED),
                    "{what}: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(
        (migrated, written, refused),
        (4, 14, 72),
        "curves that migrated, curves written at their threshold, swaps refused by the program"
    );
}

/// **The pool a complete curve migrates into is where the module says**:
/// an address derived from the config's migration, its fee option and
/// the two mints ([`DbcPool::successor`]). On each recorded curve that
/// migrated, the account at that address is on chain, is the other
/// program's, and is a pool of the curve's two mints: under DAMM v2 the
/// module of that venue opens it; under DAMM v1 its account names the
/// two mints. And the configs the module derives with are, on chain, the
/// ones the migration takes: each is the other program's and names the
/// curve program's authority as the one that may create pools under it.
#[test]
fn the_pool_a_migration_creates_is_where_the_module_says() {
    let (mut to_v2, mut to_v1, mut configs) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        if trades(&fresh, &case) {
            // The address is derived all the same, and nothing is there.
            continue;
        }
        let own = typed(&fresh, &case);
        let pair = own.pair();
        let (program, successor) = own
            .successor()
            .unwrap_or_else(|| panic!("{name}: no successor"));
        let account = case
            .accounts
            .get(&successor)
            .unwrap_or_else(|| panic!("{name}: {successor} is not in the case"));
        assert_eq!(account.owner, program, "{name}: whose the pool is");
        if program == program::migration::DAMM_V2_PROGRAM {
            let pool = dad_venue_meteora_damm_v2::MODULE
                .open(&Candidate::account(successor), &fresh.chain())
                .unwrap_or_else(|refusal| panic!("{name}: {successor}: {refusal}"));
            let theirs = pool.pair();
            assert!(
                theirs.has(&pair.base.mint) && theirs.has(&pair.quote.mint),
                "{name}"
            );
            to_v2 += 1;
        } else {
            assert_eq!(program, program::migration::DAMM_V1_PROGRAM, "{name}");
            // The pool's account: its name, the mint of its shares, then
            // the two mints.
            let mints = [&account.data[40..72], &account.data[72..104]];
            assert!(
                mints.contains(&pair.base.mint.as_ref())
                    && mints.contains(&pair.quote.mint.as_ref()),
                "{name}: the pool's two mints"
            );
            to_v1 += 1;
        }
        // The configs of the case: the other program's, with the curve
        // program's authority in them.
        let lists: [(&[Address], Address); 2] = [
            (
                &program::migration::DAMM_V2_CONFIGS,
                program::migration::DAMM_V2_PROGRAM,
            ),
            (
                &program::migration::DAMM_V1_CONFIGS,
                program::migration::DAMM_V1_PROGRAM,
            ),
        ];
        for (list, owner) in lists {
            for config in list {
                let Some(account) = case.accounts.get(config) else {
                    continue;
                };
                assert_eq!(account.owner, owner, "{name}: {config}");
                let authority = program::POOL_AUTHORITY.to_bytes();
                assert!(
                    account.data.windows(32).any(|bytes| bytes == authority),
                    "{name}: {config} does not name the curve program's authority"
                );
                configs += 1;
            }
        }
    }
    assert_eq!(
        (to_v2, to_v1, configs),
        (3, 1, 13),
        "curves migrated to DAMM v2, to DAMM v1, configs held to the chain"
    );
}

/// **A curve whose coin calls a program on transfer is not opened**, and
/// the program refuses the module's instruction on it: it trades through
/// an instruction of its own, with the accounts of the coin's program,
/// which this module does not build. The recorded one, which migrated,
/// and every recorded curve that trades written under that name.
#[test]
fn a_curve_whose_coin_calls_a_program_is_not_opened() {
    let unsupported = Err(Refusal::Unsupported(
        "a curve whose coin calls a program on transfer",
    ));
    let (_, case, fresh) = recorded("meteora-dbc-migrated").remove(0);
    let hook = case
        .accounts
        .iter()
        .find(|(_, account)| {
            account
                .data
                .starts_with(&program::account::TRANSFER_HOOK_POOL)
        })
        .map(|(key, _)| *key)
        .expect("the recorded curve of that kind");
    assert_eq!(
        DbcPool::at(hook, &fresh.chain()).map(|_| ()),
        unsupported,
        "the recorded curve"
    );
    assert_eq!(
        MODULE
            .info()
            .role(&program::PROGRAM, &case.accounts[&hook].data),
        None
    );
    let mut refused = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let mut bench = fresh.clone();
        write(
            &mut bench,
            &pool.key(),
            0,
            &program::account::TRANSFER_HOOK_POOL,
        );
        assert_eq!(
            DbcPool::at(pool.key(), &bench.chain()).map(|_| ()),
            unsupported,
            "{name}"
        );
        for input in [pair.quote.mint, pair.base.mint] {
            let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let why = sent(
                &mut bench.clone(),
                &own,
                input == pair.quote.mint,
                1_000_000,
                leg,
            )
            .err()
            .unwrap_or_else(|| panic!("{name}: the program ran the swap"));
            assert!(
                is_the_venues(&why, &program::PROGRAM, POOL_TYPE_MISMATCH),
                "{name}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!(refused, 28, "swaps refused on a curve written as that kind");
}

/// A swap each way at the largest size of the ladder the curve prices,
/// held to the quote; how many ran. At that size two fees a step of a
/// schedule apart are atoms apart: the fee the module charged is the
/// program's, or the swap does not pay the quote.
fn each_way(name: &str, case: &Case, bench: &Bench) -> u32 {
    let pool = open(bench, case);
    let pair = pool.pair();
    let mut ran = 0;
    for input in [pair.quote.mint, pair.base.mint] {
        let largest = LADDER.into_iter().rev().find(|amount| {
            quote(bench, &*pool, &input, *amount, Mode::ExactIn, Walk::WIDEST).is_ok()
        });
        if let Some(amount) = largest {
            assert!(amount >= 10_000_000, "{name}: {amount} of {input}");
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let mut bench = bench.clone();
                let amount = match mode {
                    Mode::ExactIn => amount,
                    Mode::ExactOut => {
                        quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                            .unwrap()
                            .amount
                    }
                };
                held(name, case, &mut bench, &input, amount, mode);
                ran += 1;
            }
        }
    }
    ran
}

/// A recorded curve after a buy of a fifth of what it still sells, so
/// that it has a quote to pay a sale with.
fn bought_into(name: &str, case: &Case, fresh: &Bench) -> Bench {
    let pool = open(fresh, case);
    let quote_mint = pool.pair().quote.mint;
    let want = state(fresh, &pool.key()).base_reserve / 5;
    let mut bench = fresh.clone();
    held(name, case, &mut bench, &quote_mint, want, Mode::ExactOut);
    bench
}

/// Where a config and a curve keep what a proof writes: the config's
/// base fee (its cliff, its second and third factors, its first factor
/// and its mode), the token its fee is taken in and what it counts in;
/// the curve's point of activation and what it tracks of the quote.
const CLIFF_AT: usize = 104;
const SECOND_FACTOR_AT: usize = 112;
const THIRD_FACTOR_AT: usize = 120;
const FIRST_FACTOR_AT: usize = 128;
const BASE_FEE_MODE_AT: usize = 130;
const COLLECT_FEE_MODE_AT: usize = 232;
const ACTIVATION_TYPE_AT: usize = 234;
const ACTIVATION_POINT_AT: usize = 296;

/// **A fee on a schedule steps down with the clock.** Each recorded
/// schedule has run out: the curve's point of activation is written at
/// the bench's own point, so that the schedule starts over, and the
/// clock is moved through it. At every stop the module's fee is the one
/// the program charges, to the atom of a swap each way and in each mode:
/// at the start the cliff, a point before a period ends the fee of that
/// period, at the point it ends the next one, and after the last period
/// the same fee for ever. A schedule counted in slots does not move with
/// the seconds, nor one counted in seconds with the slots. A clock a
/// point before the activation has no quote, and the program refuses the
/// swap with its error for a difference out of range.
#[test]
fn a_fee_schedule_steps_down_with_the_clock() {
    let (mut stops, mut swaps, mut early) = (0, 0, 0);
    for (name, case, fresh) in recorded("meteora-dbc-schedule-") {
        let fresh = bought_into(&name, &case, &fresh);
        let own = typed(&fresh, &case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let fee = own.config().base_fee;
        let (periods, every) = (u64::from(fee.first_factor), fee.second_factor);
        assert!(periods > 1 && every > 0, "{name}");
        let in_slots = own.config().activation_type == 0;
        let clock = fresh.clock();
        let start = if in_slots {
            clock.slot
        } else {
            clock.unix_timestamp as u64
        };
        let mut at_start = fresh.clone();
        write(
            &mut at_start,
            &pool.key(),
            ACTIVATION_POINT_AT,
            &start.to_le_bytes(),
        );
        let mut last = None;
        for (period, into) in [
            (0, 0),
            (0, every - 1),
            (1, 0),
            (1, every - 1),
            (2, 0),
            (periods / 2, 0),
            (periods - 1, every - 1),
            (periods, 0),
            (periods + 7, 3),
        ] {
            let point = start + period * every + into;
            let mut bench = at_start.clone();
            // The other unit stands still: the fee moves with the one the
            // config counts in.
            if in_slots {
                set_clock(&mut bench, point, clock.unix_timestamp);
            } else {
                set_clock(&mut bench, clock.slot, point as i64);
            }
            let now = typed(&bench, &case);
            let numerator = now
                .fee_numerator(&pair.quote.mint, &bench.clock())
                .unwrap()
                .unwrap();
            // Down a step each period, and still after the last.
            if let Some((before, fee_before)) = last {
                if period.min(periods) > before {
                    assert!(numerator < fee_before, "{name}: period {period}");
                } else {
                    assert_eq!(numerator, fee_before, "{name}: period {period}");
                }
            } else {
                assert_eq!(numerator, fee.cliff_fee_numerator, "{name}: the cliff");
            }
            last = Some((period.min(periods), numerator));
            swaps += each_way(&name, &case, &bench);
            stops += 1;
        }
        // A point before the activation.
        let mut bench = at_start.clone();
        if in_slots {
            set_clock(&mut bench, start - 1, clock.unix_timestamp);
        } else {
            set_clock(&mut bench, clock.slot, start as i64 - 1);
        }
        for input in [pair.quote.mint, pair.base.mint] {
            assert_eq!(
                quote(
                    &bench,
                    &*open(&bench, &case),
                    &input,
                    10_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::Inactive("the curve is not open yet")),
                "{name}"
            );
            let leg = by_hand(&bench, &own, input == pair.quote.mint, &|accounts| {
                trade::swap2(
                    accounts,
                    Amounts::ExactIn {
                        amount_in: 10_000_000,
                        min_out: 0,
                    },
                )
            });
            let why = sent(
                &mut bench.clone(),
                &own,
                input == pair.quote.mint,
                10_000_000,
                leg,
            )
            .err()
            .unwrap_or_else(|| panic!("{name}: the program ran a swap before the activation"));
            assert!(
                is_the_venues(&why, &program::PROGRAM, MATH_OVERFLOW),
                "{name}: {why}"
            );
            early += 1;
        }
    }
    assert_eq!(
        (stops, swaps, early),
        (36, 144, 8),
        "stops of the clock, swaps at them, swaps refused before the activation"
    );
}

/// **A dynamic fee follows the swaps and the clock.** Sequences of four
/// swaps, each priced on the curve the swap before left, with the clock
/// moved between them inside the filter period, at it, inside the decay
/// period, at it and past it. Every swap pays the module's quote to the
/// atom, and the curve it leaves, the tracker of the dynamic fee in it,
/// is the one the module said it would leave: the accumulator, the two
/// references and the time of the last move.
#[test]
fn a_dynamic_fee_follows_the_swaps_and_the_clock() {
    let (mut swaps, mut moved) = (0, 0);
    for (name, case, fresh) in recorded("meteora-dbc-dynamic-fee") {
        let fresh = bought_into(&name, &case, &fresh);
        let own = typed(&fresh, &case);
        let pair = own.pair();
        let dynamic = own.config().dynamic_fee.expect("a dynamic fee");
        let (filter, decay) = (
            u32::from(dynamic.filter_period),
            u32::from(dynamic.decay_period),
        );
        assert!(0 < filter && filter < decay, "{name}");
        for pause in [0, filter - 1, filter, decay - 1, decay, decay + 100] {
            let mut bench = fresh.clone();
            let mut fees = Vec::new();
            for (input, amount) in [
                (pair.quote.mint, 30_000_000u64),
                (pair.base.mint, 2_000_000_000),
                (pair.quote.mint, 700_000_000),
                (pair.base.mint, 90_000_000_000),
            ] {
                let now = typed(&bench, &case);
                fees.push(now.fee_numerator(&input, &bench.clock()).unwrap().unwrap());
                if quote(
                    &bench,
                    &*open(&bench, &case),
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .is_ok()
                {
                    held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                    swaps += 1;
                }
                bench.advance(pause);
            }
            let base = own.config().base_fee.cliff_fee_numerator;
            if fees.iter().any(|fee| *fee != fees[0]) {
                moved += 1;
            }
            assert!(
                fees.iter().all(|fee| *fee <= 990_000_000),
                "{name}: {fees:?}"
            );
            println!("{name}: a pause of {pause}s: fees {fees:?}, the cliff {base}");
        }
    }
    assert_eq!(
        (swaps, moved),
        (30, 11),
        "swaps in sequence, sequences in which the fee moved"
    );
}

/// Writes a rate limiter into the config of `own` and starts its window
/// at the bench's clock: a cliff of 1%, `increment` basis points more on
/// each `reference` atoms after the first, for `lasts` points.
fn limited(bench: &mut Bench, own: &DbcPool, increment: u16, lasts: u64, reference: u64) {
    let config = own.state().config;
    write(bench, &config, BASE_FEE_MODE_AT, &[2]);
    write(bench, &config, CLIFF_AT, &10_000_000u64.to_le_bytes());
    write(bench, &config, FIRST_FACTOR_AT, &increment.to_le_bytes());
    write(bench, &config, SECOND_FACTOR_AT, &lasts.to_le_bytes());
    write(bench, &config, THIRD_FACTOR_AT, &reference.to_le_bytes());
    write(bench, &config, COLLECT_FEE_MODE_AT, &[0]);
    let clock = bench.clock();
    let now = if own.config().activation_type == 0 {
        clock.slot
    } else {
        clock.unix_timestamp as u64
    };
    write(bench, &own.key(), ACTIVATION_POINT_AT, &now.to_le_bytes());
}

/// **The rate limiter charges a buy by its size, inside its window**, on
/// written states: no curve found on chain has one, and the program
/// makes no new one. A limiter is written into the config of each
/// recorded curve of two token-program mints and its window started at
/// the bench's clock.
///
/// Inside the window a buy pays the module's quote to the atom at every
/// size, with the input pinned, with the output pinned and as a partial
/// fill: under the reference amount, at it, an atom over, across tiers,
/// and past the tier at which the rate reaches 99%. The fee grows with
/// the size. The leg names the instructions sysvar after the program's
/// own accounts; without it the program refuses the buy with its own
/// error for it, and so it does the second swap of the curve in one
/// transaction. A sale is charged the cliff and names no sysvar. From
/// the point after the window a buy is charged the cliff and names none
/// either. A limiter with none of its three numbers set limits nothing.
#[test]
fn the_rate_limiter_charges_a_buy_by_its_size_inside_its_window() {
    const SINGLE_SWAP_UNCHECKED: u32 = 6_043;
    let (mut inside, mut outside, mut refused, mut sales) = (0, 0, 0, 0);
    for name in [
        "meteora-dbc-sol",
        "meteora-dbc-usdc",
        "meteora-dbc-sixteen-segments",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let recorded_pool = typed(&fresh, &case);
        let pair = recorded_pool.pair();
        for (increment, lasts, reference) in [
            (100u16, 1_000u64, 100_000_000u64),
            (10, 50, 1_000_000),
            (9_000, 7, 5_000_000_000),
        ] {
            let mut limited_bench = fresh.clone();
            limited(
                &mut limited_bench,
                &recorded_pool,
                increment,
                lasts,
                reference,
            );
            let mut fees = Vec::new();
            for amount in [
                1_000,
                reference - 1,
                reference,
                reference + 1,
                reference * 2 + 12_345,
                reference * 7,
                reference.saturating_mul(120),
                reference.saturating_mul(100_000),
            ] {
                let what = format!("{name}: a buy of {amount}, {increment} bps a {reference}");
                let pool = open(&limited_bench, &case);
                let Ok(quoted) = quote(
                    &limited_bench,
                    &*pool,
                    &pair.quote.mint,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) else {
                    continue;
                };
                fees.push((amount, quoted.fee_amount));
                let req = request(
                    &limited_bench,
                    &*pool,
                    &pair.quote.mint,
                    amount,
                    1,
                    Mode::ExactIn,
                );
                let leg = pool
                    .leg(&req, &limited_bench.chain(), &limited_bench.clock())
                    .unwrap();
                assert_eq!(leg.swap.accounts.len(), 16, "{what}");
                assert_eq!(
                    leg.swap.accounts[15].pubkey,
                    dad_token::address::INSTRUCTIONS_SYSVAR,
                    "{what}"
                );
                let mut bench = limited_bench.clone();
                held(
                    name,
                    &case,
                    &mut bench,
                    &pair.quote.mint,
                    amount,
                    Mode::ExactIn,
                );
                let mut bench = limited_bench.clone();
                held(
                    name,
                    &case,
                    &mut bench,
                    &pair.quote.mint,
                    quoted.amount,
                    Mode::ExactOut,
                );
                inside += 2;
                // Without the sysvar, and as the second swap of the curve
                // in one transaction.
                let mut bare = leg.clone();
                bare.swap.accounts.truncate(15);
                let own = typed(&limited_bench, &case);
                let why = sent(&mut limited_bench.clone(), &own, true, amount, bare)
                    .err()
                    .unwrap_or_else(|| panic!("{what}: ran without the sysvar"));
                assert!(
                    is_the_venues(&why, &program::PROGRAM, SINGLE_SWAP_UNCHECKED),
                    "{what}: {why}"
                );
                let mut twice = limited_bench.clone();
                let trader = twice.trader;
                twice
                    .fund(
                        &trader,
                        &pair.quote.mint,
                        &pair.quote.token_program,
                        amount.saturating_mul(2),
                    )
                    .unwrap();
                twice.create_token_accounts(&leg).unwrap();
                let why = twice
                    .send(&[leg.swap.clone(), leg.swap.clone()])
                    .err()
                    .unwrap_or_else(|| {
                        panic!("{what}: two swaps of the curve ran in one transaction")
                    });
                assert!(
                    is_the_venues(&why, &program::PROGRAM, SINGLE_SWAP_UNCHECKED),
                    "{what}: {why}"
                );
                refused += 2;
            }
            // The fee's share of the buy grows with its size, from the
            // cliff.
            for pair_of in fees.windows(2) {
                let ((small, fee_small), (large, fee_large)) = (pair_of[0], pair_of[1]);
                assert!(
                    u128::from(fee_large) * u128::from(small) + u128::from(large)
                        >= u128::from(fee_small) * u128::from(large),
                    "{name}: {fees:?}"
                );
            }
            // A partial fill past the curve, inside the window.
            let own = typed(&limited_bench, &case);
            let chain = limited_bench.chain();
            let clock = limited_bench.clock();
            let given = u64::MAX / 2;
            if let Ok((filled, left)) = own.partial_fill(&query(
                &chain,
                &clock,
                &pair.quote.mint,
                given,
                Mode::ExactIn,
            )) {
                let mut bench = limited_bench.clone();
                let pool = open(&bench, &case);
                let req = request(
                    &bench,
                    &*pool,
                    &pair.quote.mint,
                    given,
                    filled.amount_out,
                    Mode::ExactIn,
                );
                let leg = own
                    .partial_fill_leg(&req, &bench.chain(), &bench.clock())
                    .unwrap();
                let ran = sent(&mut bench, &own, true, given, leg)
                    .unwrap_or_else(|why| panic!("{name}: a partial fill in the window: {why}"));
                assert_eq!(
                    (
                        -ran.outcome.token_delta(&ran.leg.source),
                        ran.outcome.token_delta(&ran.leg.destination)
                    ),
                    (i128::from(filled.amount_in), i128::from(filled.amount_out)),
                    "{name}: a partial fill in the window"
                );
                assert!(
                    ran.leg_units() <= u64::from(ran.leg.compute_units),
                    "{name}: a partial fill in the window burnt {}, declared {}",
                    ran.leg_units(),
                    ran.leg.compute_units
                );
                assert_eq!(*left.state(), state(&bench, &own.key()), "{name}");
                inside += 1;
            }
            // A sale inside the window, and both ways from the point
            // after it: the cliff, and no sysvar.
            let bought = bought_into(name, &case, &limited_bench);
            inside += 1;
            let mut after = bought.clone();
            let clock = after.clock();
            if recorded_pool.config().activation_type == 0 {
                set_clock(&mut after, clock.slot + lasts + 1, clock.unix_timestamp);
            } else {
                set_clock(
                    &mut after,
                    clock.slot,
                    clock.unix_timestamp + lasts as i64 + 1,
                );
            }
            let mut last_point = bought.clone();
            if recorded_pool.config().activation_type == 0 {
                set_clock(&mut last_point, clock.slot + lasts, clock.unix_timestamp);
            } else {
                set_clock(
                    &mut last_point,
                    clock.slot,
                    clock.unix_timestamp + lasts as i64,
                );
            }
            for (bench, buys_limited) in [(&bought, true), (&last_point, true), (&after, false)] {
                let own = typed(bench, &case);
                for input in [pair.quote.mint, pair.base.mint] {
                    let buy = input == pair.quote.mint;
                    let flat = own.fee_numerator(&input, &bench.clock()).unwrap();
                    assert_eq!(flat.is_none(), buy && buys_limited, "{name}: {input}");
                    if let Some(numerator) = flat {
                        assert_eq!(numerator, 10_000_000, "{name}: the cliff");
                    }
                    let amount = if buy {
                        reference * 3
                    } else {
                        1_000_000_000_000
                    };
                    let pool = open(bench, &case);
                    if quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_err() {
                        continue;
                    }
                    let req = request(bench, &*pool, &input, amount, 1, Mode::ExactIn);
                    let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                    assert_eq!(
                        leg.swap.accounts.len(),
                        if buy && buys_limited { 16 } else { 15 }
                    );
                    let mut bench = bench.clone();
                    held(name, &case, &mut bench, &input, amount, Mode::ExactIn);
                    if buy {
                        if buys_limited {
                            inside += 1;
                        } else {
                            outside += 1;
                        }
                    } else {
                        sales += 1;
                    }
                }
            }
        }
        // None of its three numbers set: nothing is limited.
        let mut unset = fresh.clone();
        limited(&mut unset, &recorded_pool, 0, 0, 0);
        let own = typed(&unset, &case);
        assert_eq!(
            own.fee_numerator(&pair.quote.mint, &unset.clock()),
            Ok(Some(10_000_000)),
            "{name}: a limiter that is not set"
        );
        held(
            name,
            &case,
            &mut unset,
            &pair.quote.mint,
            3_000_000_000,
            Mode::ExactIn,
        );
        outside += 1;
    }
    assert_eq!(
        (inside, outside, sales, refused),
        (170, 12, 27, 134),
        "buys charged by their size, buys charged the cliff, sales, buys refused by the program"
    );
}

/// **A partial fill whose input, worked back from what the curve took,
/// is more than the amount given is refused by both**, on written
/// states: inside a rate limiter's window the fee of what the curve took
/// is found from what it leaves after its fee, by the tiers' square root,
/// and the input that leaves it can be more than the trader gave. A
/// limiter is written into three recorded curves, at numbers where a
/// buy just past the largest the curve takes whole is such a fill: the
/// module has no number for it, and the program refuses it with its own
/// error for an input over the amount given (`ExceededInputAmount`).
/// The largest buy the curve takes whole, under the same limiter, runs.
#[test]
fn a_partial_fill_that_would_take_more_than_it_was_given_is_refused_by_both() {
    const EXCEEDED_INPUT_AMOUNT: u32 = 6_085;
    let mut refused = 0;
    for (name, increment, reference, given) in [
        (
            "meteora-dbc-sol",
            33u16,
            18_404_678_525u64,
            93_448_208_635u64,
        ),
        ("meteora-dbc-usdc", 7, 4_582_261_221, 66_556_153_564),
        (
            "meteora-dbc-sixteen-segments",
            33,
            7_270_701_308,
            112_019_588_035,
        ),
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let mut bench = fresh.clone();
        limited(
            &mut bench,
            &typed(&fresh, &case),
            increment,
            1_000,
            reference,
        );
        let own = typed(&bench, &case);
        let pair = own.pair();
        let chain = bench.chain();
        let clock = bench.clock();
        // What the curve takes of it and the input worked back.
        let swap = Swap::at(own.state(), own.config(), &terms(&own), true, &clock).unwrap();
        let priced = swap.partial_fill(given).unwrap();
        assert!(
            priced.left > 0 && priced.taken > given,
            "{name}: {given} would take {}",
            priced.taken
        );
        assert!(
            own.partial_fill(&query(
                &chain,
                &clock,
                &pair.quote.mint,
                given,
                Mode::ExactIn
            ))
            .is_err(),
            "{name}: a partial fill of {given}"
        );
        let leg = by_hand(&bench, &own, true, &|accounts| {
            trade::swap2(
                &trade::Accounts {
                    instructions_sysvar: true,
                    ..*accounts
                },
                Amounts::PartialFill {
                    amount_in: given,
                    min_out: 0,
                },
            )
        });
        let why = sent(&mut bench.clone(), &own, true, given, leg)
            .err()
            .unwrap_or_else(|| panic!("{name}: the program ran a partial fill of {given}"));
        assert!(
            is_the_venues(&why, &program::PROGRAM, EXCEEDED_INPUT_AMOUNT),
            "{name}: {why}"
        );
        refused += 1;
        // The largest buy taken whole, under the same limiter, runs.
        let (mut whole, mut past) = (1u64, given);
        while past - whole > 1 {
            let middle = whole + (past - whole) / 2;
            if swap
                .partial_fill(middle)
                .is_some_and(|priced| priced.left == 0)
            {
                whole = middle;
            } else {
                past = middle;
            }
        }
        let mut run = bench.clone();
        held(
            name,
            &case,
            &mut run,
            &pair.quote.mint,
            whole,
            Mode::ExactIn,
        );
    }
    assert_eq!(refused, 3, "partial fills refused by both");
}

/// **Writes one more Token-2022 extension** on the mint or the token
/// account at `key`, after the ones it has.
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
    account.lamports = account.lamports.max(10_000_000);
    bench.svm.set_account(*key, account).unwrap();
}

/// The recorded curves whose coin is a Token-2022 mint and that trade.
fn token_2022_coins() -> Vec<(String, Case, Bench)> {
    trading()
        .into_iter()
        .filter(|(_, case, bench)| {
            typed(bench, case).pair().base.token_program == TOKEN_2022_PROGRAM
        })
        .collect()
}

/// Gives the coin of `own` a transfer fee: `older` basis points, and
/// `newer` from the epoch `from` on, neither capped; and gives the
/// curve's vault of the coin what every account of such a mint has to
/// keep what is withheld in.
fn taxed(bench: &mut Bench, own: &DbcPool, older: u16, newer: u16, from: u64) {
    let mut fee = vec![0u8; 108];
    for (at, (starts, bps)) in [(72usize, (0u64, older)), (90, (from, newer))] {
        fee[at..at + 8].copy_from_slice(&starts.to_le_bytes());
        fee[at + 8..at + 16].copy_from_slice(&u64::MAX.to_le_bytes());
        fee[at + 16..at + 18].copy_from_slice(&bps.to_le_bytes());
    }
    add_extension(bench, &own.pair().base.mint, 1, &fee);
    add_extension(bench, &own.state().base_vault, 2, &[0; 8]);
}

/// **A coin that withholds a fee on every transfer is priced on what
/// arrives**, on written states: no curve found on chain has such a coin.
/// The coin of each recorded Token-2022 curve is given a transfer fee.
/// The curve prices what reaches its vault, and the trader receives what
/// the mint leaves of what the vault sent: each way, with the input
/// pinned, with the output pinned and as a partial fill, to the atom.
/// With the mint written to change its fee from 1% to 7% at the next
/// epoch, at this one, and at the last one, the swaps pay the quote of
/// the fee of the clock's epoch.
#[test]
fn a_coin_that_withholds_a_fee_is_priced_on_what_arrives() {
    let (mut ran_all, mut partial, mut cases) = (0, 0, 0);
    for (name, case, fresh) in token_2022_coins() {
        let recorded_pool = typed(&fresh, &case);
        let pair = recorded_pool.pair();
        let epoch = fresh.clock().epoch;
        assert!(epoch > 0, "{name}");
        let mut received = Vec::new();
        for from in [epoch + 1, epoch, epoch - 1] {
            let mut bench = fresh.clone();
            taxed(&mut bench, &recorded_pool, 100, 700, from);
            let written = open(&bench, &case);
            assert_eq!(
                written.reads(&pair.base.mint, Walk::WIDEST, &bench.chain()),
                [pair.base.mint],
                "{name}: a sale reads the coin's mint again"
            );
            // A buy first, beside the creation of the trader's account of
            // the coin, which the token program makes as the mint wants
            // it; then the sales from that account.
            let (amount, _) = priced(&bench, &*written, &pair.quote.mint).unwrap();
            let quoted = quote(
                &bench,
                &*written,
                &pair.quote.mint,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap();
            received.push(quoted.amount);
            held(
                &name,
                &case,
                &mut bench,
                &pair.quote.mint,
                amount,
                Mode::ExactIn,
            );
            held(
                &name,
                &case,
                &mut bench,
                &pair.quote.mint,
                quoted.amount / 3,
                Mode::ExactOut,
            );
            ran_all += 2;
            for (amount, mode) in [
                (quoted.amount / 5, Mode::ExactIn),
                (amount / 9, Mode::ExactOut),
            ] {
                if quote(
                    &bench,
                    &*open(&bench, &case),
                    &pair.base.mint,
                    amount,
                    mode,
                    Walk::WIDEST,
                )
                .is_ok()
                {
                    held(&name, &case, &mut bench, &pair.base.mint, amount, mode);
                    ran_all += 1;
                }
            }
            // A partial fill past the curve: what leaves the trader is
            // what must be sent for what the curve took to arrive.
            let own = typed(&bench, &case);
            let chain = bench.chain();
            let clock = bench.clock();
            let given = u64::MAX / 2;
            let (filled, left) = own
                .partial_fill(&query(
                    &chain,
                    &clock,
                    &pair.quote.mint,
                    given,
                    Mode::ExactIn,
                ))
                .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            let pool = open(&bench, &case);
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                given,
                filled.amount_out,
                Mode::ExactIn,
            );
            let leg = own
                .partial_fill_leg(&req, &bench.chain(), &bench.clock())
                .unwrap();
            let mut run = bench.clone();
            let ran = sent(&mut run, &own, true, given, leg)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            assert_eq!(
                (
                    -ran.outcome.token_delta(&ran.leg.source),
                    ran.outcome.token_delta(&ran.leg.destination)
                ),
                (i128::from(filled.amount_in), i128::from(filled.amount_out)),
                "{name}: a partial fill of a coin that withholds"
            );
            assert!(
                ran.leg_units() <= u64::from(ran.leg.compute_units),
                "{name}"
            );
            assert_eq!(*left.state(), state(&run, &own.key()), "{name}");
            partial += 1;
        }
        // The fee of the next epoch is not this one's.
        assert!(
            received[0] > received[1] && received[1] == received[2],
            "{name}: {received:?}"
        );
        cases += 1;
    }
    assert_eq!(
        (cases, ran_all, partial),
        (3, 36, 9),
        "curves, swaps held to their quote, partial fills"
    );
}

/// **A mint that stops its transfers stops the curve, for the module and
/// for the program**, on written states. The coin of each recorded
/// Token-2022 curve is written, one at a time, as paused by its issuer,
/// as a mint whose tokens do not transfer (and its accounts as that
/// mint's are), and as one that calls a program on transfer. There is no
/// quote either way, and the leg the module built before is refused: by the Token-2022 program with its
/// own error for a paused mint and for a token that does not transfer,
/// and by the curve's program for a coin whose program it was given no
/// accounts for.
#[test]
fn a_mint_that_stops_its_transfers_is_refused_by_both() {
    const MINT_PAUSED: u32 = 67;
    const NON_TRANSFERABLE: u32 = 37;
    const NO_HOOK_ACCOUNTS: u32 = 6_071;
    let mut refused = 0;
    for (name, case, fresh) in token_2022_coins() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let mut paused = vec![0u8; 33];
        paused[32] = 1;
        let mut hook = vec![0u8; 64];
        hook[32..].copy_from_slice(&ANOTHER.to_bytes());
        for (kind, value, on_vault, refusal, whose, code) in [
            (
                26u16,
                paused,
                None,
                Refusal::Inactive("a mint of the curve is paused"),
                TOKEN_2022_PROGRAM,
                MINT_PAUSED,
            ),
            (
                9,
                Vec::new(),
                Some(13u16),
                Refusal::Unsupported(
                    "a mint of the curve calls a program on transfer, or does not transfer",
                ),
                TOKEN_2022_PROGRAM,
                NON_TRANSFERABLE,
            ),
            (
                14,
                hook,
                None,
                Refusal::Unsupported(
                    "a mint of the curve calls a program on transfer, or does not transfer",
                ),
                program::PROGRAM,
                NO_HOOK_ACCOUNTS,
            ),
        ] {
            let mut bench = fresh.clone();
            add_extension(&mut bench, &pair.base.mint, kind, &value);
            if let Some(kind) = on_vault {
                add_extension(&mut bench, &own.state().base_vault, kind, &[]);
            }
            let written = open(&bench, &case);
            // The trader's coins for a sale, made before the mint was
            // written: a buy on the recorded curve.
            let mut holder = fresh.clone();
            held(
                &name,
                &case,
                &mut holder,
                &pair.quote.mint,
                50_000_000,
                Mode::ExactIn,
            );
            for input in [pair.quote.mint, pair.base.mint] {
                let what = format!("{name}: {input}, the coin written with extension {kind}");
                assert_eq!(
                    quote(
                        &bench,
                        &*written,
                        &input,
                        1_000_000,
                        Mode::ExactIn,
                        Walk::WIDEST
                    ),
                    Err(refusal.clone()),
                    "{what}"
                );
                let buy = input == pair.quote.mint;
                let mut run = holder.clone();
                add_extension(&mut run, &pair.base.mint, kind, &value);
                if let Some(kind) = on_vault {
                    add_extension(&mut run, &own.state().base_vault, kind, &[]);
                }
                let amount = if buy { 1_000_000 } else { 100_000_000 };
                let req = request(&holder, &*pool, &input, amount, 1, Mode::ExactIn);
                let leg = open(&holder, &case)
                    .leg(&req, &holder.chain(), &holder.clock())
                    .unwrap();
                // Every account of a mint that does not transfer says
                // so: the trader's own, which a sale takes from, too.
                if let (Some(kind), false) = (on_vault, buy) {
                    add_extension(&mut run, &leg.source, kind, &[]);
                }
                let funds = if buy { amount } else { 0 };
                let outcome = if funds > 0 {
                    sent(&mut run, &own, buy, funds, leg).map(|_| ())
                } else {
                    run.run_alone(&leg).map(|_| ())
                };
                let why = outcome
                    .err()
                    .unwrap_or_else(|| panic!("{what}: the program ran the swap"));
                assert!(is_the_venues(&why, &whose, code), "{what}: {why}");
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 18, "swaps refused by both");
}

/// **A config of a kind the module does not know is a curve it does not
/// open, and the program refuses its swaps** with its own error for each,
/// on written states: a token the fee is taken in, a unit the schedule
/// counts in, and a way the base fee moves that neither knows.
#[test]
fn a_config_of_a_kind_nobody_knows_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded("meteora-dbc-sol") {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for (at, unknown, code) in [
            (COLLECT_FEE_MODE_AT, 2u8, 6_009u32),
            (ACTIVATION_TYPE_AT, 2, 6_007),
            (BASE_FEE_MODE_AT, 3, 6_041),
            (COLLECT_FEE_MODE_AT, 255, 6_009),
            (ACTIVATION_TYPE_AT, 255, 6_007),
            (BASE_FEE_MODE_AT, 255, 6_041),
        ] {
            let mut bench = fresh.clone();
            write(&mut bench, &own.state().config, at, &[unknown]);
            assert_eq!(
                DbcPool::at(pool.key(), &bench.chain()).map(|_| ()),
                Err(Refusal::Unsupported(
                    "a kind of curve this module does not know"
                )),
                "{name}: byte {at} at {unknown}"
            );
            for input in [pair.quote.mint, pair.base.mint] {
                let req = request(&fresh, &*pool, &input, 1_000_000_000, 1, Mode::ExactIn);
                let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                let why = sent(
                    &mut bench.clone(),
                    &own,
                    input == pair.quote.mint,
                    1_000_000_000,
                    leg,
                )
                .err()
                .unwrap_or_else(|| panic!("{name}: byte {at} at {unknown}: the swap ran"));
                assert!(
                    is_the_venues(&why, &program::PROGRAM, code),
                    "{name}: byte {at} at {unknown}: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 12, "swaps refused by both");
}

/// **The buy that completes a curve is held to the curve's vault of the
/// coin**, which the program reads then and at no other swap: after the
/// buy it must still hold what the config migrates with, the fees the
/// curve holds in the coin and what the config locks. On each recorded
/// curve the vault is written to hold exactly that after the buy that
/// completes the curve: the program runs the buy and the module prices
/// it. One atom less, the module has no quote and the program refuses
/// the buy with its own error for it. A buy that does not complete the
/// curve is priced and paid on a vault it does not read: one written
/// short of the migration.
#[test]
fn the_buy_that_completes_a_curve_is_held_to_its_vault() {
    const SHORT_FOR_THE_MIGRATION: u32 = 6_029;
    let (mut exact, mut short, mut unread) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        let chain = fresh.chain();
        let clock = fresh.clock();
        let given = u64::MAX / 2;
        let asked = query(&chain, &clock, &pair.quote.mint, given, Mode::ExactIn);
        let (filled, left) = own.partial_fill(&asked).unwrap();
        let fees = left.state().base_fees;
        let required = own.config().migration_base_threshold
            + fees.partner
            + fees.protocol
            + fees.creator
            + own.config().locked_vesting.total().unwrap();
        let vault = own.state().base_vault;
        assert!(
            balance(&fresh, &vault) >= required + filled.amount_out,
            "{name}"
        );
        for (holds_after, runs) in [(required, true), (required - 1, false)] {
            let mut bench = fresh.clone();
            write(
                &mut bench,
                &vault,
                64,
                &(holds_after + filled.amount_out).to_le_bytes(),
            );
            let written = typed(&bench, &case);
            let chain = bench.chain();
            let answer = written.partial_fill(&query(
                &chain,
                &clock,
                &pair.quote.mint,
                given,
                Mode::ExactIn,
            ));
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                given,
                filled.amount_out,
                Mode::ExactIn,
            );
            let leg = own
                .partial_fill_leg(&req, &fresh.chain(), &fresh.clock())
                .unwrap();
            let outcome = sent(&mut bench.clone(), &own, true, given, leg);
            if runs {
                assert_eq!(answer.map(|(filled, _)| filled), Ok(filled), "{name}");
                let ran = outcome.unwrap_or_else(|why| panic!("{name}: {why}"));
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(filled.amount_out),
                    "{name}"
                );
                exact += 1;
            } else {
                assert_eq!(answer.map(|_| ()), Err(Refusal::NoDepth), "{name}");
                let why = outcome.err().unwrap_or_else(|| {
                    panic!("{name}: the program completed a curve short of its migration")
                });
                assert!(
                    is_the_venues(&why, &program::PROGRAM, SHORT_FOR_THE_MIGRATION),
                    "{name}: {why}"
                );
                short += 1;
            }
        }
        // A buy that leaves the curve open reads no vault.
        if let Some((amount, pays)) = priced(&fresh, &*pool, &pair.quote.mint) {
            let mut bench = fresh.clone();
            write(&mut bench, &vault, 64, &(pays + 1).to_le_bytes());
            assert_eq!(
                quote(
                    &bench,
                    &*open(&bench, &case),
                    &pair.quote.mint,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST
                )
                .map(|quoted| quoted.amount),
                Ok(pays),
                "{name}"
            );
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                amount,
                pays,
                Mode::ExactIn,
            );
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(pays),
                "{name}"
            );
            unread += 1;
        }
    }
    assert_eq!(
        (exact, short, unread),
        (14, 14, 14),
        "completions on a vault that just covers the migration, refused an atom short, buys on \\
         a vault they do not read"
    );
}

/// **A swap that names a referral pays it a fifth of the protocol's
/// fifth of the fee, out of the vault, and pays the trader the same.**
/// The contract's leg names none; the instruction with one is written
/// with the module's own builder. On every recorded curve, each way: the
/// trader gives and receives what the module quotes for the swap without
/// a referral; the referral's token account, of the token the fee is
/// taken in, receives its share; and the curve's counters move by the
/// shares the module states for a fee with a referral
/// ([`Shares::of`]): the protocol's less the referral's, the partner's
/// and the creator's as before.
#[test]
fn a_referral_is_paid_its_share_of_the_fee_and_the_trader_the_same() {
    let (mut paid, mut nothing) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            let Some((amount, _)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            // The largest of the ladder: a fee with a share to pay.
            let amount = LADDER
                .into_iter()
                .rev()
                .find(|amount| {
                    quote(&fresh, &*pool, &input, *amount, Mode::ExactIn, Walk::WIDEST).is_ok()
                })
                .unwrap_or(amount);
            let what = format!("{name}: {amount} of {input} with a referral");
            let quoted =
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
            let fee_side = pair.side(&quoted.fee_mint).unwrap();
            let mut bench = fresh.clone();
            // The referral's account, of the token the fee is in.
            bench
                .fund(&ANOTHER, &fee_side.mint, &fee_side.token_program, 1)
                .unwrap();
            let referral =
                dad_token::pda::ata(&ANOTHER, &fee_side.token_program, &fee_side.mint).unwrap();
            let had = balance(&bench, &referral);
            let before = state(&bench, &pool.key());
            let leg = by_hand(&bench, &own, buy, &|accounts| {
                trade::swap2(
                    &trade::Accounts {
                        referral_token_account: Some(referral),
                        ..*accounts
                    },
                    Amounts::ExactIn {
                        amount_in: amount,
                        min_out: quoted.amount,
                    },
                )
            });
            let ran = sent(&mut bench, &own, buy, amount, leg)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                (
                    -ran.outcome.token_delta(&ran.leg.source),
                    ran.outcome.token_delta(&ran.leg.destination)
                ),
                (i128::from(amount), i128::from(quoted.amount)),
                "{what}: the trader's amounts"
            );
            let shares = Shares::of(
                quoted.fee_amount,
                true,
                own.config().creator_trading_fee_percentage,
            )
            .unwrap();
            assert_eq!(
                shares.protocol + shares.referral + shares.partner + shares.creator,
                quoted.fee_amount,
                "{what}"
            );
            assert_eq!(
                shares.referral,
                quoted.fee_amount / 5 / 5,
                "{what}: a fifth of a fifth"
            );
            assert_eq!(
                balance(&bench, &referral) - had,
                shares.referral,
                "{what}: the referral's"
            );
            let after = state(&bench, &pool.key());
            let (new, old) = if quoted.fee_mint == pair.base.mint {
                (after.base_fees, before.base_fees)
            } else {
                (after.quote_fees, before.quote_fees)
            };
            assert_eq!(
                [
                    new.protocol - old.protocol,
                    new.partner - old.partner,
                    new.creator - old.creator,
                    new.total_protocol - old.total_protocol,
                    new.total_trading - old.total_trading
                ],
                [
                    shares.protocol,
                    shares.partner,
                    shares.creator,
                    shares.protocol,
                    shares.trading()
                ],
                "{what}: the curve's counters"
            );
            if shares.referral == 0 {
                nothing += 1;
            } else {
                paid += 1;
            }
        }
    }
    assert_eq!(
        (paid, nothing),
        (25, 0),
        "swaps that paid a referral, swaps whose fee had no share for one"
    );
}

/// **The program's first swap instruction runs the same swap.** `swap`
/// takes an input and a minimum, and is `swap2` with its input pinned:
/// written with the module's own builder, on every recorded curve and
/// each way, it pays the module's quote to the atom, and asked one atom
/// more it is refused with the program's error for its limit.
#[test]
fn the_first_swap_instruction_pays_the_same_quote() {
    let mut ran_all = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let what = format!("{name}: {amount} of {input} by the first instruction");
            for (min_out, runs) in [(pays, true), (pays + 1, false)] {
                let leg = by_hand(&fresh, &own, buy, &|accounts| {
                    trade::swap(accounts, amount, min_out)
                });
                assert_eq!(leg.swap.data.len(), trade::SWAP_DATA_LEN, "{what}");
                let mut bench = fresh.clone();
                match (sent(&mut bench, &own, buy, amount, leg), runs) {
                    (Ok(ran), true) => {
                        assert_eq!(
                            (
                                -ran.outcome.token_delta(&ran.leg.source),
                                ran.outcome.token_delta(&ran.leg.destination)
                            ),
                            (i128::from(amount), i128::from(pays)),
                            "{what}"
                        );
                        assert_eq!(
                            state(&bench, &pool.key()),
                            *own.after(&query(
                                &fresh.chain(),
                                &fresh.clock(),
                                &input,
                                amount,
                                Mode::ExactIn
                            ))
                            .unwrap()
                            .1
                            .state(),
                            "{what}: the curve it leaves"
                        );
                        ran_all += 1;
                    }
                    (Err(why), false) => assert!(
                        is_the_venues(&why, &program::PROGRAM, EXCEEDED_SLIPPAGE),
                        "{what}: {why}"
                    ),
                    (other, _) => {
                        panic!("{what}: {:?}", other.map(|ran| ran.outcome.compute_units))
                    }
                }
            }
        }
    }
    assert_eq!(ran_all, 25, "swaps by the first instruction");
}

/// **A minimum of zero is the request's, and the program takes it.** A
/// request that asks nothing writes zero where the program reads its
/// minimum, and the swap runs and pays the quote. The program then runs
/// also a swap too small to pay an atom, which has no quote: it takes the
/// input and pays nothing; asked one atom, the program refuses it.
#[test]
fn a_minimum_of_zero_is_the_requests_and_the_program_takes_it() {
    let (mut paid, mut paid_nothing) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            // An amount with a quote, and the largest of the first three
            // of the ladder that the curve takes whole and pays nothing
            // for.
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let swap_at =
                Swap::at(own.state(), own.config(), &terms(&own), buy, &fresh.clock()).unwrap();
            let unpaid = LADDER.into_iter().take(3).rev().find(|amount| {
                swap_at
                    .partial_fill(*amount)
                    .is_some_and(|filled| filled.left == 0 && filled.sent == 0)
            });
            for (amount, pays) in
                std::iter::once((amount, pays)).chain(unpaid.map(|amount| (amount, 0)))
            {
                let what = format!("{name}: {amount} of {input} for nothing less");
                let mut req = request(&fresh, &*pool, &input, amount, pays, Mode::ExactIn);
                req.slippage_bps = 10_000;
                assert_eq!(req.min_out(), 0);
                let leg = pool
                    .leg(&req, &fresh.chain(), &fresh.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                assert_eq!(leg.swap.data[16..24], [0; 8], "{what}");
                let mut bench = fresh.clone();
                let ran = sent(&mut bench, &own, buy, amount, leg)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    (
                        -ran.outcome.token_delta(&ran.leg.source),
                        ran.outcome.token_delta(&ran.leg.destination)
                    ),
                    (i128::from(amount), i128::from(pays)),
                    "{what}"
                );
                assert!(
                    ran.leg_units() <= u64::from(ran.leg.compute_units),
                    "{what}"
                );
                if pays == 0 {
                    assert_eq!(
                        quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST),
                        Err(Refusal::NoDepth),
                        "{what}"
                    );
                    refused_by_both(&case, &fresh, &input, amount, EXCEEDED_SLIPPAGE)
                        .unwrap_or_else(|| panic!("{what}: no leg"));
                    paid_nothing += 1;
                } else {
                    paid += 1;
                }
            }
        }
    }
    assert_eq!(
        (paid, paid_nothing),
        (25, 23),
        "swaps at a minimum of zero that paid their quote, that paid nothing"
    );
}

/// **The leg names the accounts the program needs, and no other does**:
/// with any one of the accounts of the module's instruction that is not
/// the trader's or a program replaced by another account, the program
/// refuses the swap, on each recorded curve and each way.
#[test]
fn a_swap_with_another_account_in_the_place_of_one_is_refused() {
    let mut refused = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            let Some((amount, _)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            // The authority, the config, the curve, the two vaults, the
            // two mints and the account of the program's events.
            for at in [0usize, 1, 2, 5, 6, 7, 8, 13] {
                let mut other = leg.clone();
                // The other mint for a mint, the other vault for a vault,
                // a wallet for the rest.
                other.swap.accounts[at].pubkey = match at {
                    5 => leg.swap.accounts[6].pubkey,
                    6 => leg.swap.accounts[5].pubkey,
                    7 => leg.swap.accounts[8].pubkey,
                    8 => leg.swap.accounts[7].pubkey,
                    _ => ANOTHER,
                };
                let why = sent(&mut fresh.clone(), &own, buy, amount, other)
                    .err()
                    .unwrap_or_else(|| panic!("{name}: {input}: ran with another account at {at}"));
                assert!(
                    is_an_error_of(&why, &program::PROGRAM),
                    "{name}: {input}: account {at}: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(
        refused, 200,
        "swaps refused with another account in the place of one"
    );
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
    assert_eq!(images, 72, "images held to the chain's");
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
        (1, 1),
        "builds the module names, builds the cases ran"
    );
    assert_eq!(info.program, program::PROGRAM);
}

/// **The module registers beside the others**, and a curve's account and
/// its config are told for what they are by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_pumpfun::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_clmm::MODULE,
        &dad_venue_raydium_v4::MODULE,
    ])
    .unwrap();
    let (_, case, fresh) = recorded("meteora-dbc-sol").remove(0);
    let key = pool_of(&case);
    let own = typed(&fresh, &case);
    for (address, role) in [(key, Role::Pool), (own.state().config, Role::Config)] {
        let account = &case.accounts[&address];
        let roles: Vec<(Address, Role)> = registry
            .roles(&account.owner, &account.data)
            .map(|(venue, role)| (venue.info().program, role))
            .collect();
        assert_eq!(roles, [(program::PROGRAM, role)]);
    }
    // A curve names its coin and its config, and its address is theirs
    // and the quote mint's: the module derives nothing from a coin alone.
    assert!(MODULE.derive(&own.pair().base.mint).is_empty());
    assert_eq!(
        program::pool(
            &own.state().config,
            &own.pair().base.mint,
            &own.pair().quote.mint
        ),
        Some(key)
    );
    assert!(std::ptr::eq(
        registry.by_program(&program::PROGRAM).unwrap().info(),
        MODULE.info()
    ));
}

/// **What an amount is worth at the curve's price is what small swaps
/// come to on the program.** On every recorded curve and each way, the
/// answer of [`Swap::at_spot`] for an amount is never under what the
/// program pays a swap of it, over five sizes from a thousand times the
/// first the curve prices down to a ten-thousandth of it; and at the
/// nearest of them the program pays that answer to a part in a thousand:
/// the price before the swap, the fee taken. A large swap is under it by
/// what it moves the price, a small one by the atom its fee is rounded
/// up to. The same for an output pinned: the program never takes less
/// than the answer.
#[test]
fn what_an_amount_is_worth_at_the_curves_price_is_what_small_swaps_come_to() {
    let (mut held_all, mut ways) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let own = typed(&fresh, &case);
        let pair = pool.pair();
        // The mints' own fees are no part of a rate: curves whose mints
        // withhold nothing.
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            let swap_at =
                Swap::at(own.state(), own.config(), &terms(&own), buy, &fresh.clock()).unwrap();
            let Some((first, _)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let mut closest = None;
            for amount in [
                first * 1_000,
                first * 30,
                first,
                first / 100,
                first / 10_000,
            ] {
                let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let what = format!("{name}: {amount} of {input} at the curve's price");
                let worth = swap_at
                    .at_spot(amount, true)
                    .unwrap_or_else(|| panic!("{what}: no rate"));
                let mut bench = fresh.clone();
                let done = held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                assert_eq!(done.received, quoted.amount, "{what}");
                assert!(
                    done.received <= worth,
                    "{what}: paid {} over {worth}",
                    done.received
                );
                // The nearest of the sizes: a large one moves the price,
                // and a small one is an atom of fee from its rate.
                let lost = worth - done.received;
                if closest.is_none_or(|(least, of): (u64, u64)| {
                    u128::from(lost) * u128::from(of) < u128::from(least) * u128::from(worth)
                }) {
                    closest = Some((lost, worth));
                }
                // What it costs with the output pinned is no less than
                // the answer for that output.
                let cost = swap_at.at_spot(quoted.amount, false).unwrap();
                let mut bench = fresh.clone();
                let pinned = held(
                    &name,
                    &case,
                    &mut bench,
                    &input,
                    quoted.amount,
                    Mode::ExactOut,
                );
                assert!(
                    pinned.paid >= cost,
                    "{what}: took {} under {cost}",
                    pinned.paid
                );
                held_all += 2;
            }
            if let Some((lost, worth)) = closest {
                assert!(
                    u128::from(lost) * 1_000 <= u128::from(worth),
                    "{name}: {input}: the nearest swap lost {lost} of {worth}"
                );
                ways += 1;
            }
        }
    }
    assert_eq!(
        (held_all, ways),
        (204, 25),
        "swaps held to the answer, ways whose nearest swap comes to it"
    );
}

/// The largest input of `input` the module prices on `bench`, and the
/// first it refuses: `None` where it prices none of the ladder's.
fn largest_buy(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    let has_price =
        |amount: u64| quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST).is_ok();
    let mut last = LADDER.into_iter().find(|amount| has_price(*amount))?;
    let mut refused = u64::MAX / 2;
    while refused - last > 1 {
        let middle = last + (refused - last) / 2;
        if has_price(middle) {
            last = middle;
        } else {
            refused = middle;
        }
    }
    Some((last, refused))
}

/// The smallest buy whose input, its fee taken, brings what the curve
/// tracks of the quote to the threshold it migrates at: `None` where the
/// curve has no fee at its size here (inside a rate limiter's window).
fn completing(own: &DbcPool, bench: &Bench) -> Option<u64> {
    let need = own
        .config()
        .migration_quote_threshold
        .checked_sub(own.state().quote_reserve)?;
    if !terms(own).collect.fee_on_input(true) {
        return Some(need);
    }
    let numerator = own
        .fee_numerator(&own.pair().quote.mint, &bench.clock())
        .ok()??;
    let net = |gross: u64| excluded_fee(numerator, gross).unwrap().0;
    let mut gross = included_fee(numerator, need)?.0;
    while gross > 0 && net(gross - 1) >= need {
        gross -= 1;
    }
    while net(gross) < need {
        gross += 1;
    }
    Some(gross)
}

/// **What a leg declares of compute is what its swap burns, and little
/// more.** On every recorded curve as it was recorded and after a buy of
/// nearly all it sells, each way, with the input pinned, with the output
/// pinned and as a partial fill, over amounts from nine atoms up, each
/// eight times the one before: no swap burns more than its leg
/// declares, on one segment or on sixteen, and the legs declare a few
/// hundred units over the burn. So with more on the mint of a coin under
/// Token-2022, an extension at a time up to nine. So with the buy that
/// completes a curve with its price still inside the last segment: what
/// a curve tracks of the quote has drifted above what its segments hold
/// to its price, by the rounding of every swap, and the program completes
/// a curve when it tracks the threshold, wherever its price is. That buy
/// is the smallest that brings it there, and one halfway to the largest,
/// on each curve as recorded and as bought, in each mode. The numbers are
/// the model's (`venues/meteora-dbc/src/pool.rs`), each the most
/// measured.
#[test]
fn a_leg_declares_what_its_swap_burns_and_little_more() {
    let mut over = Vec::new();
    let (mut most_burnt, mut segments) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        // The curve bought up to a fiftieth short of its last buy: sales
        // walk down what a buy walked up.
        let (last, _) = largest_buy(&fresh, &*pool, &pair.quote.mint).unwrap();
        let mut bought = fresh.clone();
        held(
            &name,
            &case,
            &mut bought,
            &pair.quote.mint,
            last - last / 50,
            Mode::ExactIn,
        );
        for start in [&fresh, &bought] {
            let own = typed(start, &case);
            let pool = open(start, &case);
            for input in [pair.quote.mint, pair.base.mint] {
                let buy = input == pair.quote.mint;
                let side = pair.side(&input).unwrap();
                for mode in 0..3u8 {
                    let mut amount = 1u64;
                    while amount < u64::MAX / 4 {
                        amount = amount.saturating_mul(8) + 1;
                        let chain = start.chain();
                        let clock = start.clock();
                        let pinned = if mode == 2 {
                            Mode::ExactOut
                        } else {
                            Mode::ExactIn
                        };
                        let asked = query(&chain, &clock, &input, amount, pinned);
                        let (amount_in, amount_out) = match mode {
                            0 | 2 => match pool.quote(&asked) {
                                Ok(quoted) if mode == 0 => (amount, quoted.amount),
                                Ok(quoted) => (quoted.amount, amount),
                                Err(_) => continue,
                            },
                            _ => match own.partial_fill(&asked) {
                                Ok((filled, _)) => (amount, filled.amount_out),
                                Err(_) => continue,
                            },
                        };
                        let mut bench = start.clone();
                        let trader = bench.trader;
                        bench
                            .fund(&trader, &input, &side.token_program, amount_in)
                            .unwrap();
                        let req = request(&bench, &*pool, &input, amount_in, amount_out, pinned);
                        let leg = if mode == 1 {
                            own.partial_fill_leg(&req, &bench.chain(), &bench.clock())
                        } else {
                            pool.leg(&req, &bench.chain(), &bench.clock())
                        }
                        .unwrap();
                        let declared = u64::from(leg.compute_units);
                        let outcome = bench.run(&leg).unwrap_or_else(|why| {
                            panic!("{name}: {amount} of {input}, mode {mode}: {why}")
                        });
                        let burnt = outcome.units_of_last(1);
                        assert!(
                            burnt <= declared,
                            "{name}: {amount} of {input}, mode {mode}: burnt {burnt}, declared {declared}"
                        );
                        over.push(declared - burnt);
                        most_burnt = most_burnt.max(burnt);
                        let terms = terms(&own);
                        let swap_at =
                            Swap::at(own.state(), own.config(), &terms, buy, &clock).unwrap();
                        let steps = match mode {
                            2 => swap_at.exact_out(amount),
                            _ => swap_at.partial_fill(amount),
                        }
                        .map_or(0, |priced| priced.steps);
                        segments = segments.max(steps);
                    }
                }
            }
        }
    }
    // The buys that complete a curve inside its last segment.
    let (mut completions, mut on_the_price) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let mut bought = fresh.clone();
        let (largest, _) = largest_buy(&fresh, &*pool, &pair.quote.mint).unwrap();
        held(
            &name,
            &case,
            &mut bought,
            &pair.quote.mint,
            largest - largest / 50,
            Mode::ExactIn,
        );
        for start in [&fresh, &bought] {
            let own = typed(start, &case);
            let pool = open(start, &case);
            let Some(least) = completing(&own, start) else {
                continue;
            };
            let Some((largest, _)) = largest_buy(start, &*pool, &pair.quote.mint) else {
                continue;
            };
            let halfway = least + largest.saturating_sub(least) / 2;
            for amount in if halfway > least {
                vec![least, halfway]
            } else {
                vec![least]
            } {
                let chain = start.chain();
                let clock = start.clock();
                let Ok((quoted, after)) = own.after(&query(
                    &chain,
                    &clock,
                    &pair.quote.mint,
                    amount,
                    Mode::ExactIn,
                )) else {
                    continue;
                };
                let config = own.config();
                if after.state().quote_reserve < config.migration_quote_threshold
                    || after.state().sqrt_price >= config.migration_sqrt_price
                {
                    continue;
                }
                for mode in 0..3u8 {
                    let mut bench = start.clone();
                    let (amount_in, amount_out, pinned) = match mode {
                        2 => (
                            quote(
                                &bench,
                                &*pool,
                                &pair.quote.mint,
                                quoted.amount,
                                Mode::ExactOut,
                                Walk::WIDEST,
                            )
                            .unwrap()
                            .amount,
                            quoted.amount,
                            Mode::ExactOut,
                        ),
                        _ => (amount, quoted.amount, Mode::ExactIn),
                    };
                    let trader = bench.trader;
                    bench
                        .fund(
                            &trader,
                            &pair.quote.mint,
                            &pair.quote.token_program,
                            amount_in,
                        )
                        .unwrap();
                    let req = request(
                        &bench,
                        &*pool,
                        &pair.quote.mint,
                        amount_in,
                        amount_out,
                        pinned,
                    );
                    let leg = if mode == 1 {
                        own.partial_fill_leg(&req, &bench.chain(), &bench.clock())
                    } else {
                        pool.leg(&req, &bench.chain(), &bench.clock())
                    }
                    .unwrap();
                    let declared = u64::from(leg.compute_units);
                    let outcome = bench.run(&leg).unwrap_or_else(|why| {
                        panic!("{name}: the completing buy of {amount}, mode {mode}: {why}")
                    });
                    let burnt = outcome.units_of_last(1);
                    assert_eq!(
                        (
                            -outcome.token_delta(&leg.source),
                            outcome.token_delta(&leg.destination)
                        ),
                        (i128::from(amount_in), i128::from(amount_out)),
                        "{name}: the completing buy of {amount}, mode {mode}"
                    );
                    let left = state(&bench, &own.key());
                    assert!(
                        left.quote_reserve >= config.migration_quote_threshold
                            && left.sqrt_price <= config.migration_sqrt_price,
                        "{name}: {amount}, mode {mode}: not completed"
                    );
                    // An output pinned can land on the price the curve
                    // migrates at, which the program takes.
                    on_the_price += u32::from(left.sqrt_price == config.migration_sqrt_price);
                    assert!(
                        burnt <= declared,
                        "{name}: the completing buy of {amount}, mode {mode}: burnt {burnt}, \
                         declared {declared}"
                    );
                    over.push(declared - burnt);
                    completions += 1;
                }
            }
        }
    }

    // A coin under Token-2022 with more on its mint, an extension at a
    // time up to nine: the program and the token program read each.
    let mut extended = 0;
    for (name, case, fresh) in token_2022_coins() {
        let pair = typed(&fresh, &case).pair();
        let mut bench = fresh.clone();
        held(
            &name,
            &case,
            &mut bench,
            &pair.quote.mint,
            50_000_000,
            Mode::ExactIn,
        );
        for (kind, len) in [
            (3u16, 32usize),
            (12, 32),
            (10, 52),
            (25, 56),
            (27, 64),
            (20, 64),
            (22, 64),
        ] {
            add_extension(&mut bench, &pair.base.mint, kind, &vec![0; len]);
            for (input, amount) in [
                (pair.quote.mint, 30_000_000u64),
                (pair.base.mint, 1_000_000_000),
            ] {
                let mut run = bench.clone();
                let done = held(&name, &case, &mut run, &input, amount, Mode::ExactIn);
                over.push(u64::from(done.declared) - done.units);
                extended += 1;
            }
        }
    }
    assert_eq!(extended, 42, "swaps of a coin with more on its mint");
    over.sort_unstable();
    let (least, median, most) = (over[0], over[over.len() / 2], over[over.len() - 1]);
    println!(
        "{} swaps: declared over burnt by {least} at the least, {median} at the median, {most} \
         at the most; the most burnt {most_burnt}, on {segments} segments",
        over.len()
    );
    assert_eq!(
        (
            over.len(),
            completions,
            on_the_price,
            least,
            median,
            most,
            most_burnt,
            segments
        ),
        (2_359, 129, 2, 68, 594, 3_923, 90_867, 16),
        "swaps, buys that completed a curve inside its last segment (with the output pinned, on \
         the price it migrates at), the least, the median and the most a leg declared over its \
         burn, the most a swap burnt, the most segments one was priced on"
    );
}
