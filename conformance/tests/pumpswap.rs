//! **The PumpSwap module against PumpSwap's programs.**
//!
//! Every recorded pool (migrated and not, quoted in SOL, in USDC and in a
//! token, a mayhem coin, coins that pay cashback, pools of earlier and
//! shorter layouts, a pool with SOL as its base, one with a single atom of
//! it, one whose quote vault is near the most a balance can be) is opened
//! by the module from the bench's accounts. The module quotes, builds, and
//! the program runs what it built with a slippage of zero: a quote one atom
//! above what the program pays reverts, one atom below fails the
//! comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, COMPUTE_BUDGET_INSTRUCTION_UNITS, TRADER_LAMPORTS, WALLETS};
use dad_conformance::proof::{
    self, burns_what_is_declared, creations, is_an_error_of, is_the_venues, lamports_beyond, names,
    one_atom_short, quote, recorded, request, short_by_an_atom, swap, swap_alone, unaccounted,
    venue_refuses, with_input, Ran,
};
use dad_conformance::{Bench, Case, Chain};
use dad_token::address::{RENT_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::compute;
use dad_token::rent::{self, NoRate};
use dad_venue::{
    check, Accounts, Address, Candidate, Clock, Decline, Held, Leg, LegReq, Mode, Pool, Refusal,
    Role, Venue, Walk,
};
use dad_venue_pumpswap::accounts::{GlobalConfig, PoolState};
use dad_venue_pumpswap::trade::{self, Amounts, FirstFamily};
use dad_venue_pumpswap::{program, PumpSwapPool, ACCUMULATOR_LEN, MODULE};
use solana_instruction::{AccountMeta, Instruction};

const CASES: &str = "pumpswap-";

/// The program's own errors for a swap past its limit, by their numbers
/// and the names its log gives them: a buy of a pinned spend that would
/// deliver fewer coins than its minimum
/// (`BuySlippageBelowMinBaseAmountOut`); a pinned buy that would take
/// more than its maximum, and a sale that would pay less than its
/// minimum (`ExceededSlippage`). The same under both families.
const TOO_FEW_COINS: u32 = 6_040;

/// The program's own errors for the other refusals a proof is about, by
/// their numbers and, where its list names them, by their names: a pinned
/// buy of more than the pool holds (`BuyMoreBaseAmountThanPoolReserves`);
/// a cost its arithmetic cannot reach (6024, 6025);
/// an account in the buyback wallet's place that is not the one its
/// config's list has for the pool (6053), and a list of the first family's
/// remaining accounts that is not the pool's shape (6062); a fee table
/// with no row for the pool (6082).
const MORE_THAN_THE_POOL: u32 = 6_016;
const ARITHMETIC_STOPS: u32 = 6_024;
const ARITHMETIC_STOPS_TOO: u32 = 6_025;
const NOT_THE_LISTS: u32 = 6_053;
const NOT_THE_POOLS_LIST: u32 = 6_062;
const NO_ROW: u32 = 6_082;
const EXCEEDED_SLIPPAGE: u32 = 6_004;

/// The error the program refuses `req` with, one atom past its limit.
fn past_its_limit(pool: &dyn Pool, req: &LegReq) -> u32 {
    match (req.input == pool.pair().quote.mint, req.mode) {
        (true, Mode::ExactIn) => TOO_FEW_COINS,
        _ => EXCEEDED_SLIPPAGE,
    }
}

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
const ANOTHER: Address = wallet(WALLETS - 1);

/// A wallet that is none of the bench's, nor on any list of the program's.
const STRANGER: Address = Address::new_from_array([0xA7; 32]);

/// The most a trader is given to pay with: all a balance can be, less
/// room for the rent a token account of wrapped SOL holds beside it.
const MOST: u64 = u64::MAX - 10_000_000;

/// The amounts a pool is asked for, each way: from a thousand atoms to
/// fifty SOL or fifty thousand dollars.
const LADDER: [u64; 6] = [
    1_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
    50_000_000_000,
];

/// **What every swap is held to** ([`proof::holds`]), **and what a swap of
/// this venue is held to besides**: its leg declares no less than its
/// instructions burnt, and each transfer it made burnt no more than its
/// mint's number. The number is the leg's own, by its instruction, by
/// the transfers of its two mints and by the tries of the addresses the
/// program derives for it, with nothing in it for what a caller sends
/// beside the swap and nothing missing from it.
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
    transfers_burn_what_their_mints_say(bench, case, pool, ran)?;
    Ok(())
}

/// **Every transfer of a swap burnt what `dad-token` reads off its
/// mint, and the swap made no more transfers than its leg declares.**
///
/// A leg declares, beside the program's own units, one transfer of the
/// base and two of the quote, four under the first family and one less
/// for a mayhem coin, each at what its token program burns for the mint
/// ([`dad_token::compute::transfer_units`]). The calls the swap's
/// instruction made of the token programs are read from the runtime's
/// lines, and held to that: taken from the one that burnt the most
/// down, each burnt no more than the transfer the leg declares in its
/// place. And where the two mints are as the case recorded them, each
/// burnt the number of one of the two mints, to the unit.
fn transfers_burn_what_their_mints_say(
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    ran: &Ran,
) -> Result<(), String> {
    let pair = pool.pair();
    let read = |side: &dad_venue::Side| -> Result<(u64, bool), String> {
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
    let (quote, quote_recorded) = read(&pair.quote)?;
    // The second family's instruction names 17 accounts, the first's 23
    // and more.
    let first_family = ran.leg.swap.accounts.len() > 17;
    // A mayhem coin's swap moves the quote once less.
    let mayhem = state(bench, &pool.key()).is_mayhem_mode == Some(true);
    let quote_transfers = (if first_family { 4 } else { 2 }) - usize::from(mayhem);
    let mut declared = vec![base];
    declared.extend(std::iter::repeat_n(quote, quote_transfers));
    declared.sort_unstable_by(|a, b| b.cmp(a));
    let calls = ran.outcome.token_calls();
    let mut burnt: Vec<u64> = calls.iter().map(|(_, units)| *units).collect();
    burnt.sort_unstable_by(|a, b| b.cmp(a));
    if burnt.is_empty() {
        return Err("the swap moved no token".into());
    }
    if burnt.len() > declared.len() || burnt.iter().zip(&declared).any(|(burnt, of)| burnt > of) {
        return Err(format!(
            "the swap's transfers burnt {burnt:?}, and the leg declares {declared:?} for them"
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

/// The case's pool, opened from the bench as it is now.
fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

fn state(bench: &Bench, key: &Address) -> PoolState {
    PoolState::decode(&bench.account(key).unwrap().data).unwrap()
}

/// The balance of a token account of the bench.
fn balance(bench: &Bench, key: &Address) -> u64 {
    dad_token::account::balance(&bench.chain(), key).unwrap()
}

/// What the pool prices on, as the chain has it: its base vault, and its
/// quote vault with the virtual reserve its account carries.
fn reserves(bench: &Bench, key: &Address) -> (u64, i128) {
    let pool = state(bench, key);
    (
        balance(bench, &pool.pool_base_token_account),
        i128::from(balance(bench, &pool.pool_quote_token_account))
            + pool.virtual_quote_reserves.unwrap_or(0),
    )
}

/// The event the program logs for the one swap of a transaction, and
/// whether it is a buy's.
fn event(logs: &[String]) -> (Vec<u8>, bool) {
    const BUY: [u8; 8] = [103, 244, 82, 31, 44, 245, 119, 119];
    const SELL: [u8; 8] = [62, 47, 55, 10, 165, 3, 220, 42];
    let mut events = logs
        .iter()
        .filter_map(|line| line.strip_prefix("Program data: "))
        .filter_map(dad_conformance::rpc::unbase64)
        .filter(|data| data.len() > 8 && (data[..8] == BUY || data[..8] == SELL));
    let data = events.next().expect("no event of a swap in the logs");
    assert!(events.next().is_none(), "two swaps in one transaction");
    let buy = data[..8] == BUY;
    (data, buy)
}

/// Where the cashback's fee is in a swap's event: after the event's eight
/// bytes, fourteen numbers, seven addresses, the creator's rate and fee;
/// on a buy the volume it counted, its minimum and the instruction's name;
/// then the cashback's rate and fee.
fn cashback_at(data: &[u8], buy: bool) -> usize {
    if buy {
        let name = 401;
        let len = u32::from_le_bytes(data[name..name + 4].try_into().unwrap()) as usize;
        name + 4 + len + 8
    } else {
        368
    }
}

/// **What the program says it charged**, read from the event it logs for
/// a swap: the liquidity providers' share, and the three shares together
/// (the creator's is paid as cashback on a coin that pays it).
fn charged(logs: &[String]) -> (u64, u64) {
    let (data, buy) = event(logs);
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    let (lp, protocol, creator) = (word(80), word(96), word(352));
    (lp, lp + protocol + creator + word(cashback_at(&data, buy)))
}

/// **What the program says it priced a swap on**, read from the same
/// event: the pool's base vault and quote vault before the swap, the rates
/// of the four shares together in basis points, what a buy delivered or a
/// sale sold of the base, and of the quote what a buy put in net of its
/// fees, or what a sale's coins fetched before its fees.
struct PricedOn {
    base_vault: u64,
    quote_vault: u64,
    bps: u64,
    base: u64,
    quote: u64,
}

fn priced_on(logs: &[String]) -> PricedOn {
    let (data, buy) = event(logs);
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    PricedOn {
        base_vault: word(48),
        quote_vault: word(56),
        bps: word(72) + word(88) + word(344) + word(cashback_at(&data, buy) - 8),
        base: word(16),
        quote: if buy { word(112) } else { word(64) },
    }
}

/// Writes `bytes` into an account of the bench at `at`.
fn write(bench: &mut Bench, key: &Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
}

/// Sets the balance of a token account of the bench. A wrapped SOL
/// account's lamports are its rent and its balance.
fn set_balance(bench: &mut Bench, key: &Address, amount: u64) {
    let mut account = bench.account(key).unwrap();
    let held = u64::from_le_bytes(account.data[64..72].try_into().unwrap());
    account.data[64..72].copy_from_slice(&amount.to_le_bytes());
    if account.data[..32] == WRAPPED_SOL_MINT.to_bytes() {
        account.lamports = account.lamports - held + amount;
    }
    bench.svm.set_account(*key, account).unwrap();
}

/// What a swap of `amount` of `input` did, held to its quote and to what
/// every swap is held to.
struct Done {
    req: LegReq,
    ran: Ran,
    /// What the destination received, and what the source lost.
    received: u64,
    paid: u64,
}

/// **An exact-in swap at zero slippage, held to the module's quote**: the
/// destination receives the quote to the atom, one atom more is refused by
/// the venue, the fee the quote states is the one the program says it
/// charged and the one its accounts show, the vaults, the rates and the
/// curve the program says it priced on are what the pool tells as its own
/// type, and everything a swap is held to holds.
fn exact_in(name: &str, case: &Case, bench: &mut Bench, input: &Address, amount: u64) -> Done {
    let pool = open(bench, case);
    let pair = pool.pair();
    let buy = *input == pair.quote.mint;
    let what = format!("{name}: {amount} of {input}");
    let quoted = quote(bench, &*pool, input, amount, Mode::ExactIn, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let req = request(bench, &*pool, input, amount, quoted.amount, Mode::ExactIn);
    // One atom more than the quote is not paid: the minimum the leg wrote
    // is the request's.
    one_atom_short(bench, &*pool, &req, past_its_limit(&*pool, &req))
        .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
    let (_, effective_before) = reserves(bench, &pool.key());
    // What the pool says, as its own type, of the reserves the swap is
    // priced on and of the whole fee it is charged.
    let typed = PumpSwapPool::at(pool.key(), &bench.chain()).unwrap();
    let tracked = typed.tracked_reserves(&bench.chain()).unwrap();
    let bps = typed
        .fee_bps(input, &bench.chain(), &bench.clock())
        .unwrap()
        .unwrap();
    let ran = swap(bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, &*pool, &req, &ran, (amount, quoted.amount))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let received = ran.outcome.token_delta(&ran.leg.destination);
    let paid = -ran.outcome.token_delta(&ran.leg.source);
    assert_eq!(received, i128::from(quoted.amount), "{what}: received");
    // A sale takes all it is given. A buy takes what prices it and its
    // fees, which are the spend or one atom under it: that atom stays with
    // the trader.
    let whole = i128::from(amount);
    assert!(
        paid == whole || (buy && paid == whole - 1),
        "{what}: the trader paid {paid}"
    );
    // The fee the quote states, twice: as the program says it, and as its
    // accounts show it. The effective reserve moved by what priced the
    // swap and by the liquidity providers' share, which stays in it:
    // everything else the trader paid, or did not receive, is fee.
    assert_eq!(quoted.fee_mint, pair.quote.mint, "{what}");
    let (lp, total) = charged(&ran.outcome.logs);
    assert_eq!(quoted.fee_amount, total, "{what}: the fee the program says");
    // What the program says it priced the swap on is what the pool tells
    // as its own type: the two vaults it logs, the rate, and the curve on
    // the base vault and the effective quote reserve, which the vaults
    // alone are not.
    let told = priced_on(&ran.outcome.logs);
    assert_eq!(
        (told.base_vault, told.quote_vault, told.bps),
        (tracked.base, tracked.vault, bps),
        "{what}: the vaults and the rate the program says"
    );
    let (base, effective) = (u128::from(tracked.base), u128::from(tracked.quote));
    let curve = if buy {
        // A buy is priced on one atom less than it put in net of its fees.
        let priced = u128::from(told.quote - 1);
        (base * priced / (effective + priced), u128::from(told.base))
    } else {
        (
            effective * u128::from(told.base) / (base + u128::from(told.base)),
            u128::from(told.quote),
        )
    };
    assert_eq!(
        curve.0, curve.1,
        "{what}: the curve on the reserves the pool tells"
    );
    let (_, effective_after) = reserves(bench, &pool.key());
    let moved = effective_after - effective_before;
    let shown = if buy {
        paid - (moved - i128::from(lp))
    } else {
        (-moved + i128::from(lp)) - received
    };
    assert_eq!(
        i128::from(quoted.fee_amount),
        shown,
        "{what}: the fee shown"
    );
    Done {
        req,
        ran,
        received: received as u64,
        paid: paid as u64,
    }
}

/// **A swap the module refuses is one the program refuses**: the same
/// swap, built for one atom out, is sent all the same.
fn refused_by_both(
    name: &str,
    case: &Case,
    fresh: &Bench,
    input: &Address,
    amount: u64,
    by: &Address,
) -> String {
    let pool = open(fresh, case);
    let mut bench = fresh.clone();
    let req = request(&bench, &*pool, input, amount, 1, Mode::ExactIn);
    let what = format!("{name}: {amount} of {input}");
    let sent = swap(&mut bench, &*pool, &req).unwrap_or_else(|decline| panic!("{what}: {decline}"));
    let why = sent
        .outcome
        .err()
        .unwrap_or_else(|| panic!("{what}: the module refuses it and the program ran it"));
    assert!(
        is_an_error_of(&why, by),
        "{what}: refused, and not with an error of {by}'s own: {why}"
    );
    why
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets and in each mode, was recorded or was asked for at
/// the slot and found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named, mut no_pinned_sale) = (0, 0, 0);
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
                    let req = request(&bench, &*pool, &input, 1_000_000, 1, mode);
                    let leg = match pool.leg(&req, &bench.chain(), &bench.clock()) {
                        Ok(leg) => leg,
                        // The program has no sale that pins its output.
                        Err(Decline::ExactOutShape(_)) => {
                            assert_eq!((input, mode), (pair.base.mint, Mode::ExactOut));
                            no_pinned_sale += 1;
                            continue;
                        }
                        Err(decline) => panic!("{what}: wallet {who}, {mode:?}: {decline}"),
                    };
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
        (read, named, no_pinned_sale),
        // Legs on a pool quoted in wrapped SOL name neither the listed
        // wallets' accounts of it nor, for their creation, the wallets.
        (152, 12_424, 112),
        "accounts read, accounts named, sales no leg pins"
    );
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool; and where the module has no number, the
/// program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut bought, mut sold, mut refused, mut short_of_the_spend) = (0, 0, 0, 0);
    let (mut over, mut furthest) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            for amount in LADDER {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        let done = exact_in(&name, &case, &mut bench, &input, amount);
                        // The wallet's first swap: the leg creates the
                        // account the program keeps of its volume, first
                        // and at the top level.
                        assert_eq!(done.ran.leg.before.len(), 1, "{name}");
                        check::descriptor(
                            &MODULE,
                            &*pool,
                            &done.req,
                            &ANOTHER,
                            &fresh.chain(),
                            &fresh.clock(),
                        )
                        .unwrap_or_else(|why| panic!("{name}: {amount} of {input}: {why}"));
                        if done.ran.over_declared_permille() > 0 {
                            over += 1;
                            furthest = furthest.max(done.ran.over_declared_permille());
                        }
                        println!(
                            "{name}: {amount} of {input}: {} out, leg declared {} and burnt {}",
                            done.received,
                            done.ran.leg.compute_units,
                            done.ran.leg_units()
                        );
                        if buy {
                            bought += 1;
                            short_of_the_spend += u32::from(done.paid < amount);
                        } else {
                            sold += 1;
                        }
                    }
                    Err(Refusal::NoDepth) => {
                        let why = refused_by_both(
                            &name,
                            &case,
                            &fresh,
                            &input,
                            amount,
                            &program::PROGRAM,
                        );
                        println!("{name}: {amount} of {input}: refused by both ({why})");
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
    }
    println!("{over} swaps burnt more than the leg declared, the furthest by {furthest}‰");
    // The cases' own numbers: a case recorded again changes them, and so
    // does a module that answers otherwise.
    assert_eq!(
        (bought, sold, refused, short_of_the_spend, over),
        (71, 71, 26, 0, 0),
        "bought, sold, refused by both, buys that took an atom less than the spend, over"
    );
}

/// **A buy on a quote vault that holds less than the fees the pool keeps
/// in it is refused by both**. The fees kept are inside the vault,
/// so no pool on chain is in that state: it is written here. On every
/// recorded pool whose account carries the fees, with the fees made a
/// million lamports where the case has fewer (or two atoms more than its
/// virtual reserve below zero, where that is more), the quote vault one atom
/// under them has the program refuse a buy of either mode with its own
/// arithmetic's error (6023), and the module refuse it before; at exactly
/// the fees the program runs the buy the module quotes.
#[test]
fn a_buy_on_a_vault_under_the_fees_it_keeps_is_refused_by_both() {
    const UNDERFLOW: u32 = 6_023;
    let (mut refused, mut ran) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool_state = state(&fresh, &key);
        let (Some(protocol), Some(creator)) = (pool_state.protocol_fees, pool_state.creator_fees)
        else {
            continue;
        };
        let mut written = fresh.clone();
        // A million lamports of fees at the least, and two atoms more than
        // a virtual reserve below zero takes off the vault: the vault an
        // atom under the fees still leaves the pool an atom of effective
        // reserve, which has depth.
        let deficit = pool_state
            .virtual_quote_reserves
            .map_or(0, |virtual_quote| {
                u64::try_from(-virtual_quote).unwrap_or(0)
            });
        let least = 1_000_000.max(deficit + 2);
        let kept = if protocol + creator < least {
            write(&mut written, &key, 271, &(least - creator).to_le_bytes());
            least
        } else {
            protocol + creator
        };
        let vault = pool_state.pool_quote_token_account;
        let pair = open(&written, &case).pair();
        let input = pair.quote.mint;
        for held in [kept - 1, kept] {
            let mut bench = written.clone();
            set_balance(&mut bench, &vault, held);
            let pool = open(&bench, &case);
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                // A spend of the fees, an atom more than the vault holds
                // under them; a thousand atoms of the base out.
                let amount = if mode == Mode::ExactIn { kept } else { 1_000 };
                let what = format!("{name}: vault {held}, fees {kept}, {mode:?} {amount}");
                let quoted = quote(&bench, &*pool, &input, amount, mode, Walk::WIDEST);
                if held < kept {
                    assert_eq!(
                        quoted.as_ref().err(),
                        Some(&Refusal::Degenerate(
                            "the quote vault holds less than the fees the pool keeps in it"
                        )),
                        "{what}"
                    );
                    let req = match mode {
                        Mode::ExactIn => request(&bench, &*pool, &input, amount, 1, mode),
                        Mode::ExactOut => request(&bench, &*pool, &input, MOST, amount, mode),
                    };
                    let mut sent_on = bench.clone();
                    let sent = swap(&mut sent_on, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let why = sent
                        .outcome
                        .err()
                        .unwrap_or_else(|| panic!("{what}: the program ran it"));
                    assert!(
                        is_the_venues(&why, &program::PROGRAM, UNDERFLOW),
                        "{what}: {why}"
                    );
                    refused += 1;
                } else if mode == Mode::ExactIn {
                    quoted.unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                    exact_in(&name, &case, &mut bench, &input, amount);
                    ran += 1;
                }
            }
        }
    }
    assert_eq!(
        (refused, ran),
        (20, 10),
        "buys refused by both under the fees, run at them"
    );
}

/// **A buy whose fees leave an atom of the spend takes one atom less.**
/// Where the net of a spend and its fees add up to less than the spend,
/// the program takes them and no more, under either family of
/// instructions: the quote is of the same tokens, and its fee is the one
/// charged.
#[test]
fn a_buy_takes_its_net_and_its_fees_and_no_more() {
    let mut left = 0;
    for (name, spends) in [
        // 25 and 5 basis points: 4,000 and its fees of 12 are 4,012.
        ("pumpswap-flat", [4_012u64, 4_013, 4_014]),
        // 2, 93 and 30, under the first family: 10,000 and 125.
        ("pumpswap-cashback", [10_125, 10_126, 10_127]),
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let quote_mint = open(&fresh, &case).pair().quote.mint;
        let done = spends.map(|spend| {
            let mut bench = fresh.clone();
            exact_in(name, &case, &mut bench, &quote_mint, spend)
        });
        // The middle spend is one atom over what is taken, and buys what
        // the spend under it buys; the one above buys no more, and is
        // taken whole.
        assert_eq!(
            done.each_ref().map(|d| d.paid),
            [spends[0], spends[0], spends[2]],
            "{name}"
        );
        assert_eq!(done[1].received, done[0].received, "{name}");
        left += 1;
    }
    assert_eq!(left, 2);
}

/// **A buy that pins the base wanted**: the program delivers exactly it
/// and takes exactly what the module quoted.
#[test]
fn a_pinned_buy_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut nothing) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let (base, _) = reserves(&fresh, &pool.key());
        // From an atom to all but an atom of what the pool holds.
        for want in [1, base / 1_000_000, base / 1_000, base / 7, base - 1] {
            let what = format!("{name}: {want} of the base, pinned");
            let quoted = match quote(
                &fresh,
                &*pool,
                &pair.quote.mint,
                want,
                Mode::ExactOut,
                Walk::WIDEST,
            ) {
                Ok(quoted) => quoted,
                // Nothing asked.
                Err(Refusal::Degenerate(_)) => {
                    assert_eq!(want, 0, "{what}");
                    nothing += 1;
                    continue;
                }
                // A cost past any balance, or past what the quote vault
                // can still take: the program refuses the buy with all
                // the trader has allowed.
                Err(Refusal::NoDepth) => {
                    let mut bench = fresh.clone();
                    let req = request(&bench, &*pool, &pair.quote.mint, MOST, want, Mode::ExactOut);
                    let sent = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let why = sent
                        .outcome
                        .err()
                        .unwrap_or_else(|| panic!("{what}: no price, and the program ran it"));
                    // The program's own error; or, on the pool whose quote
                    // vault is near the most a balance can be, the
                    // Token-2022 program's (`Overflow`).
                    assert!(
                        is_the_venues(&why, &program::PROGRAM, ARITHMETIC_STOPS)
                            || is_the_venues(&why, &program::PROGRAM, ARITHMETIC_STOPS_TOO)
                            || (name == "pumpswap-huge-quote"
                                && is_the_venues(&why, &TOKEN_2022_PROGRAM, 14)),
                        "{what}: {why}"
                    );
                    println!("{what}: refused by both ({why})");
                    refused += 1;
                    continue;
                }
                Err(other) => panic!("{what}: {other}"),
            };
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
            one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: for {}: {why}", quoted.amount));
            holds(&bench, &case, &*pool, &req, &ran, (quoted.amount, want))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.leg.amount_in_at, None,
                "{what}: a pinned output goes verbatim"
            );
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(want),
                "{what}: the base pinned"
            );
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.source),
                -i128::from(quoted.amount),
                "{what}: the quote the trader paid"
            );
            let (_, total) = charged(&ran.outcome.logs);
            assert_eq!(
                (quoted.fee_mint, quoted.fee_amount),
                (pair.quote.mint, total),
                "{what}: the fee the program says"
            );
            ran_all += 1;
        }
        // All the pool holds, and more, cannot be bought: neither says a
        // price, and the program refuses the buy with all the trader has
        // allowed.
        for want in [base, base + 1] {
            assert_eq!(
                quote(
                    &fresh,
                    &*pool,
                    &pair.quote.mint,
                    want,
                    Mode::ExactOut,
                    Walk::WIDEST
                ),
                Err(Refusal::NoDepth),
                "{name}: {want}"
            );
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &pair.quote.mint, MOST, want, Mode::ExactOut);
            let sent = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{name}: {want}: {decline}"));
            let why = sent
                .outcome
                .err()
                .unwrap_or_else(|| panic!("{name}: the program sold {want}"));
            assert!(
                is_the_venues(&why, &program::PROGRAM, MORE_THAN_THE_POOL)
                    || is_the_venues(&why, &program::PROGRAM, ARITHMETIC_STOPS_TOO),
                "{name}: {want}: {why}"
            );
        }
    }
    assert_eq!(
        (ran_all, refused, nothing),
        (49, 14, 7),
        "pinned buys, refused by both, of nothing"
    );
}

/// **A leg for another wallet pays that wallet**, each way and under
/// either family of instructions: the program pays into the token account
/// its instruction names, whoever owns it, and the trader's own account of
/// that mint is not touched.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(
                MODULE.info().pays_another_wallet(&pair, &input),
                "{name}: {input}"
            );
            let what = format!("{name}: {input} for another wallet");
            let amount = 1_000_000;
            let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            let mut bench = fresh.clone();
            // An account of the output of the trader's own, which must not
            // be the one paid.
            let output = pair.other(&input).unwrap();
            let trader = bench.trader;
            let own = bench
                .fund(&trader, &output.mint, &output.token_program, 77)
                .unwrap();
            let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            req.recipient = ANOTHER;
            one_atom_short(&bench, &*pool, &req, past_its_limit(&*pool, &req))
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let paid = ran.outcome.tokens[&ran.leg.destination]
                .1
                .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
            assert_eq!(paid.owner, ANOTHER, "{what}: whose account was paid");
            assert_eq!(paid.amount, quoted.amount, "{what}: what it was paid");
            assert_ne!(ran.leg.destination, own, "{what}");
            assert_eq!(
                balance(&bench, &own),
                77,
                "{what}: the trader's own account"
            );
            paid_all += 1;
        }
    }
    assert_eq!(paid_all, 22, "legs for another wallet");
}

/// **The account the program keeps of a trader's volume.** Its length is
/// the one the module budgets its rent on; a wallet's first swap creates
/// it first and at the payer's cost; and where somebody sent lamports to
/// its address, the creation takes only what the rent still lacks.
#[test]
fn the_volume_accumulator_costs_what_the_leg_declares() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let accumulator = program::user_volume_accumulator(&fresh.trader).unwrap();
        assert!(fresh.account(&accumulator).is_none(), "{name}");
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        // A swap the pool prices, whichever way that is.
        let Some((input, amount, quoted)) =
            [pair.quote.mint, pair.base.mint]
                .into_iter()
                .find_map(|input| {
                    let amount = 1_000_000;
                    quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .ok()
                        .map(|quoted| (input, amount, quoted))
                })
        else {
            panic!("{name}: no swap of a million atoms either way");
        };
        for funded in [0u64, 1, 500_000, rent, rent + 9] {
            let what = format!("{name}: a first swap, {funded} lamports at the accumulator");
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
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            one_atom_short(&bench, &*pool, &req, past_its_limit(&*pool, &req))
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(ran.leg.before.len(), 1, "{what}: created first");
            assert_eq!(
                ran.leg.payer_rent,
                rent.saturating_sub(funded),
                "{what}: what the leg declares"
            );
            assert_eq!(
                lamports_beyond(&bench, &*pool, &req, &ran, (amount, quoted.amount)),
                i128::from(ran.leg.payer_rent),
                "{what}: what the creation took"
            );
            let made = bench.account(&accumulator).unwrap();
            assert_eq!(made.owner, program::PROGRAM, "{what}");
            assert_eq!(made.data.len(), ACCUMULATOR_LEN, "{what}: its length");
            // The swap after it finds the account: nothing first, and no
            // rent.
            let pool = open(&bench, &case);
            let (input, again) = [input, pair.other(&input).unwrap().mint]
                .into_iter()
                .find_map(|input| {
                    quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .ok()
                        .map(|quoted| (input, quoted))
                })
                .unwrap_or_else(|| panic!("{what}: again: no swap either way"));
            let req = request(&bench, &*pool, &input, amount, again.amount, Mode::ExactIn);
            one_atom_short(&bench, &*pool, &req, past_its_limit(&*pool, &req))
                .unwrap_or_else(|why| panic!("{what}: again: one atom more: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: again: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: again: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, again.amount))
                .unwrap_or_else(|why| panic!("{what}: again: {why}"));
            assert!(ran.leg.before.is_empty(), "{what}: again");
            assert_eq!(ran.leg.payer_rent, 0, "{what}: again");
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 70, "first swaps, and the swaps after them");
}

/// The bench's chain, but for one account the caller does not hold.
struct Without<'a>(Chain<'a>, Address);

impl Accounts for Without<'_> {
    fn get(&self, key: &Address) -> Held {
        if *key == self.1 {
            Held::NotHeld
        } else {
            self.0.get(key)
        }
    }
}

/// **A caller that does not hold the trader's volume accumulator.** The
/// leg cannot create the account first, so the swap creates it where it is
/// missing: the leg declares its rent, and the program takes exactly that,
/// out of the trader's lamports. The minimum is still the request's: the
/// swap runs with no slippage allowed, and asked for one atom more it is
/// refused.
#[test]
fn an_accumulator_the_caller_does_not_hold_is_created_by_the_swap() {
    let (mut buys, mut sales, mut no_price) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let accumulator = program::user_volume_accumulator(&fresh.trader).unwrap();
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            let amount = 3_000_000;
            let what = format!("{name}: {amount} of {input}, the accumulator not held");
            let mut bench = fresh.clone();
            let Ok(quoted) = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                no_price += 1;
                continue;
            };
            let side = pair.side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, amount)
                .unwrap();
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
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
            assert_eq!(leg.before.len(), 1, "{what}: created first");
            assert_eq!(leg.payer_rent, rent, "{what}: the rent declared");
            assert_eq!(leg.rent_ahead, rent, "{what}: ahead of the swap");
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
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted.amount),
                "{what}: received"
            );
            // The second family names the accumulator on every swap and
            // creates it; the first names it on a buy, and on a sale of a
            // coin that pays cashback.
            let made = bench.account(&accumulator);
            assert_eq!(
                lamports_beyond(&bench, &*pool, &req, &ran, (amount, quoted.amount)),
                i128::from(rent),
                "{what}: the swap took the accumulator's rent"
            );
            let made = made.unwrap_or_else(|| panic!("{what}: no accumulator"));
            assert_eq!(
                (made.owner, made.data.len()),
                (program::PROGRAM, ACCUMULATOR_LEN),
                "{what}"
            );
            if buy {
                buys += 1;
            } else {
                sales += 1;
            }
        }
    }
    assert_eq!(
        (buys, sales, no_price),
        (12, 12, 4),
        "buys, sales, swaps with no price"
    );
}

/// What a caller holds of the account the program keeps of a trader's
/// volume: the chain's own, or nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Knows {
    Held,
    NotHeld,
}

/// The leg of `req` for a caller that holds the bench's chain, with the
/// trader's accumulator or without it.
fn leg_for(bench: &Bench, pool: &dyn Pool, req: &LegReq, knows: Knows) -> Result<Leg, Decline> {
    let accumulator = program::user_volume_accumulator(&req.trader).unwrap();
    match knows {
        Knows::Held => pool.leg(req, &bench.chain(), &bench.clock()),
        Knows::NotHeld => pool.leg(req, &Without(bench.chain(), accumulator), &bench.clock()),
    }
}

/// The lamports a leg has a wallet send `to` ahead of its swap, by the
/// System program's transfers.
fn sent_to(leg: &Leg, to: &Address) -> u64 {
    leg.before
        .iter()
        .filter(|ix| {
            ix.program_id == SYSTEM_PROGRAM
                && ix.data.len() == 12
                && ix.data[..4] == 2u32.to_le_bytes()
                && ix.accounts.get(1).map(|meta| meta.pubkey) == Some(*to)
        })
        .map(|ix| u64::from_le_bytes(ix.data[4..].try_into().unwrap()))
        .sum()
}

/// What the System program burns for a transfer sent to it at the top
/// level of a transaction. It is a program of the runtime's own, which
/// logs nothing of what it burns: the transaction's total says it.
const TRANSFER_UNITS: u64 = 150;

/// What the runtime's own programs burnt in a transaction: all of it less
/// what each of the others logged.
fn the_runtimes_own(ran: &Ran) -> u64 {
    ran.outcome.compute_units - ran.outcome.units.iter().sum::<u64>()
}

/// **What a leg declares for the payer's transfer**: over the leg of the
/// same request the trader pays for, built on the same accounts, the
/// transfer where the leg sends the pool one ([`TRANSFER_UNITS`]), and
/// nothing where it sends none.
fn declares_the_transfer(
    what: &str,
    pool: &dyn Pool,
    req: &LegReq,
    accounts: &dyn Accounts,
    clock: &Clock,
    leg: &Leg,
) {
    assert_ne!(req.payer, req.trader, "{what}");
    let own = LegReq {
        payer: req.trader,
        ..*req
    };
    let the_traders = pool
        .leg(&own, accounts, clock)
        .unwrap_or_else(|decline| panic!("{what}: the trader paying: {decline}"));
    assert_eq!(sent_to(&the_traders, &pool.key()), 0, "{what}");
    assert_eq!(
        u64::from(leg.compute_units) - u64::from(the_traders.compute_units),
        if sent_to(leg, &pool.key()) > 0 {
            TRANSFER_UNITS
        } else {
            0
        },
        "{what}: declared for another payer over the trader's own leg"
    );
}

/// What the runtime's own programs burn in a transaction that carries
/// `leg`: the compute budget's one instruction, and the payer's transfer
/// where the leg sends the pool at `key` one.
fn the_runtimes_for(leg: &Leg, key: &Address) -> u64 {
    COMPUTE_BUDGET_INSTRUCTION_UNITS
        + if sent_to(leg, key) > 0 {
            TRANSFER_UNITS
        } else {
            0
        }
}

/// The swaps a proof of the payer's runs: a buy with its spend pinned, a
/// buy with its coins pinned, and a sale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Way {
    Buy,
    PinnedBuy,
    Sale,
}

const WAYS: [Way; 3] = [Way::Buy, Way::PinnedBuy, Way::Sale];

/// A swap as a request asks it: what it gives, which of its amounts is
/// pinned, and the two amounts, in and out.
#[derive(Debug, Clone, Copy)]
struct Asked {
    input: Address,
    mode: Mode,
    amounts: (u64, u64),
}

/// **The swap the pool prices `way`, of the first of `sizes` it has a
/// price for**, on the state the bench is in: that amount in at its
/// quote; or, pinned, the coins that amount of the quote mint buys, at
/// what they cost. `None` where the pool has no price for any: a sale too
/// small to be paid an atom, a buy on a pool with nothing to sell.
fn asked(bench: &Bench, pool: &dyn Pool, way: Way, sizes: &[u64]) -> Option<Asked> {
    sizes
        .iter()
        .find_map(|amount| asked_of(bench, pool, way, *amount))
}

/// [`asked`], of one size.
fn asked_of(bench: &Bench, pool: &dyn Pool, way: Way, amount: u64) -> Option<Asked> {
    let pair = pool.pair();
    let quoted = |input: &Address, amount: u64, mode: Mode| {
        quote(bench, pool, input, amount, mode, Walk::WIDEST)
            .ok()
            .map(|quoted| quoted.amount)
    };
    let (quote_mint, base_mint) = (pair.quote.mint, pair.base.mint);
    match way {
        Way::Buy => Some(Asked {
            input: quote_mint,
            mode: Mode::ExactIn,
            amounts: (amount, quoted(&quote_mint, amount, Mode::ExactIn)?),
        }),
        Way::PinnedBuy => {
            let coins = quoted(&quote_mint, amount, Mode::ExactIn)?;
            Some(Asked {
                input: quote_mint,
                mode: Mode::ExactOut,
                amounts: (quoted(&quote_mint, coins, Mode::ExactOut)?, coins),
            })
        }
        Way::Sale => Some(Asked {
            input: base_mint,
            mode: Mode::ExactIn,
            amounts: (amount, quoted(&base_mint, amount, Mode::ExactIn)?),
        }),
    }
}

/// The first swap of `amount` in the pool prices, a buy or else a sale.
fn priced(bench: &Bench, pool: &dyn Pool, amount: u64) -> Option<Asked> {
    [Way::Buy, Way::Sale]
        .into_iter()
        .find_map(|way| asked_of(bench, pool, way, amount))
}

/// What the same swap came to, the trader paying for itself.
struct Own {
    /// All the program took from the trader for the venue.
    for_the_venue: i128,
    /// What of it went to the pool's account, and the lamports that
    /// account is left with.
    for_the_pool: i128,
    the_pool_after: u64,
    /// The compute its leg declares, and what the runtime's own programs
    /// burnt in its transaction.
    declared: u32,
    the_runtimes: u64,
}

/// **The same swap, the trader paying for itself**, on the state the
/// bench is in and for the same caller, whose trader holds the input: all
/// the program took from the trader for the venue, what of it went to the
/// pool's account, and the lamports that account is left with. A leg the
/// trader pays for sends the pool nothing ahead of the swap: the swap
/// takes it. The bench is left as it was.
fn the_traders_own(
    what: &str,
    case: &Case,
    bench: &Bench,
    pool: &dyn Pool,
    knows: Knows,
    asked: &Asked,
) -> Own {
    let mut own = bench.clone();
    own.payer = own.trader;
    // It pays the fee and the venue: its wallet as the bench makes one.
    let mut wallet_of_the_trader = own.account(&own.trader).unwrap();
    wallet_of_the_trader.lamports = TRADER_LAMPORTS;
    own.svm
        .set_account(own.trader, wallet_of_the_trader)
        .unwrap();
    let key = pool.key();
    let (amount_in, amount_out) = asked.amounts;
    let req = request(&own, pool, &asked.input, amount_in, amount_out, asked.mode);
    let leg = leg_for(&own, pool, &req, knows)
        .unwrap_or_else(|decline| panic!("{what}: the trader paying: {decline}"));
    assert_eq!(sent_to(&leg, &key), 0, "{what}: the trader paying");
    let before = own.account(&key).unwrap().lamports;
    let creations = creations(&own, &leg);
    let outcome = own
        .run(&leg)
        .unwrap_or_else(|why| panic!("{what}: the trader paying: {why}"));
    let ran = Ran {
        leg,
        outcome,
        creations,
    };
    holds(&own, case, pool, &req, &ran, asked.amounts)
        .unwrap_or_else(|why| panic!("{what}: the trader paying: {why}"));
    let after = own.account(&key).unwrap().lamports;
    Own {
        for_the_venue: lamports_beyond(&own, pool, &req, &ran, asked.amounts),
        for_the_pool: i128::from(after) - i128::from(before),
        the_pool_after: after,
        declared: ran.leg.compute_units,
        the_runtimes: the_runtimes_own(&ran),
    }
}

/// What a swap another wallet paid for came to.
struct Paid {
    /// What the payer sent the pool's account ahead of the swap.
    sent: u64,
    /// All the payer paid for the venue: that, and the accumulator.
    for_the_venue: u64,
    /// What the runtime's own programs burnt in the transaction.
    the_runtimes: u64,
}

/// **A swap another wallet pays for**, the bench's payer paying, on the
/// state the bench is in and on what the caller holds there: the swap
/// asked, at its quote, by a trader whose wallet holds the least a wallet
/// can, and not one lamport for the venue.
///
/// Asked one atom more, or with its output pinned allowed one atom less,
/// it is refused. The payer's instructions run first: a transfer to the
/// pool's account of what it lacks, where it lacks anything, and the
/// creation of the trader's accumulator, unless the caller holds one that
/// is there. That transfer is what the program takes for the pool from a
/// trader that pays for itself on the same state ([`the_traders_own`]),
/// to the lamport, and the pool's account is left with what that swap
/// leaves it. The swap runs and is held as every swap is. All the payer
/// pays for the venue is what the program takes from that trader, to the
/// lamport; the trader's wallet is as it was, to the lamport; and the
/// accumulator is there after it.
///
/// The creation, where the leg carries it for an account that is there,
/// is sent alone too: the account after it is the account before it, to
/// the byte and to the lamport, and the payer is out by the transaction's
/// fee and nothing else.
///
/// The compute: the runtime's own programs burn what the compute budget's
/// one instruction does, and as much again where the leg sends the pool a
/// transfer ([`TRANSFER_UNITS`]); and the leg declares, over the same
/// swap's leg the trader pays for, exactly that transfer.
fn another_wallet_pays(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    pool: &dyn Pool,
    knows: Knows,
    asked: &Asked,
) -> Paid {
    let (payer, trader, key) = (bench.payer, bench.trader, pool.key());
    assert_ne!(payer, trader, "{what}");
    let pair = pool.pair();
    assert!(!pair.base.native && !pair.quote.native, "{what}");
    let (input, (amount_in, amount_out)) = (&asked.input, asked.amounts);
    let side = pair.side(input).unwrap();
    let accumulator = program::user_volume_accumulator(&trader).unwrap();
    let rent = bench
        .svm
        .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
    let at_the_address = bench.account(&accumulator);
    let was_there = at_the_address
        .as_ref()
        .is_some_and(|account| account.owner == program::PROGRAM);
    // What the creation of the accumulator takes: nothing where it is
    // there, and what the address lacks of its rent where it is not.
    let to_create_it = if was_there {
        0
    } else {
        rent.saturating_sub(
            at_the_address
                .as_ref()
                .map_or(0, |account| account.lamports),
        )
    };
    bench
        .fund(&trader, input, &side.token_program, amount_in)
        .unwrap();
    let own = the_traders_own(what, case, bench, pool, knows, asked);
    // The trader's wallet: the least a wallet holds.
    let least = bench.svm.minimum_balance_for_rent_exemption(0);
    let mut wallet_of_the_trader = bench.account(&trader).unwrap();
    wallet_of_the_trader.lamports = least;
    bench.svm.set_account(trader, wallet_of_the_trader).unwrap();
    let req = request(bench, pool, input, amount_in, amount_out, asked.mode);
    assert_eq!((req.payer, req.trader), (payer, trader), "{what}");
    let built = |req: &LegReq| {
        leg_for(bench, pool, req, knows).unwrap_or_else(|decline| panic!("{what}: {decline}"))
    };
    let short = built(&short_by_an_atom(&req));
    venue_refuses(bench, pool, &req, &short, past_its_limit(pool, &req))
        .unwrap_or_else(|why| panic!("{what}: one atom short: {why}"));
    let leg = built(&req);
    // What is sent is the program's number, not the leg's: what it takes
    // for the pool from a trader that pays for itself.
    let sent = sent_to(&leg, &key);
    assert_eq!(
        i128::from(sent),
        own.for_the_pool,
        "{what}: what the payer sends the pool, against what the program takes for it from a \
         trader that pays for itself"
    );
    // The payer's instructions: what the pool lacks first, then the
    // creation, which only a caller that holds the accumulator leaves out.
    let creates = !(knows == Knows::Held && was_there);
    assert_eq!(
        leg.before.len(),
        usize::from(sent > 0) + usize::from(creates),
        "{what}: the instructions before the swap"
    );
    if sent > 0 {
        let transfer = &leg.before[0];
        let metas: Vec<_> = transfer
            .accounts
            .iter()
            .map(|meta| (meta.pubkey, meta.is_signer, meta.is_writable))
            .collect();
        assert_eq!(
            (transfer.program_id, metas),
            (
                SYSTEM_PROGRAM,
                vec![(payer, true, true), (key, false, true)]
            ),
            "{what}: what the pool lacks is sent by the payer"
        );
    }
    if creates {
        let init = leg.before.last().unwrap();
        assert_eq!(
            *init,
            trade::init_user_volume_accumulator(&payer, &trader, &accumulator),
            "{what}: the creation is the payer's"
        );
        if was_there {
            // Sent alone to an account that is there, it changes nothing
            // of it and takes nothing.
            let mut alone = bench.clone();
            let outcome = alone
                .send(std::slice::from_ref(init))
                .unwrap_or_else(|why| panic!("{what}: the creation alone: {why}"));
            assert_eq!(
                alone.account(&accumulator),
                at_the_address,
                "{what}: an accumulator that is there, after the payer's creation"
            );
            assert_eq!(
                outcome.lamport_delta(&payer),
                -i128::from(outcome.fee),
                "{what}: what the creation alone took from the payer"
            );
        }
    }
    // What the leg declares: what it sends, and the accumulator, to the
    // lamport where the caller holds it and its whole rent where not.
    let declared = match knows {
        Knows::Held => to_create_it,
        Knows::NotHeld => rent,
    };
    assert_eq!(
        leg.payer_rent,
        sent + declared,
        "{what}: what the leg declares"
    );
    let creations = creations(bench, &leg);
    let outcome = bench
        .run(&leg)
        .unwrap_or_else(|why| panic!("{what}: quoted {amount_out} for {amount_in}: {why}"));
    let ran = Ran {
        leg,
        outcome,
        creations,
    };
    holds(bench, case, pool, &req, &ran, asked.amounts)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(ran.outcome.signers, [payer, trader], "{what}");
    let for_the_venue = lamports_beyond(bench, pool, &req, &ran, asked.amounts);
    assert_eq!(
        for_the_venue,
        i128::from(sent + to_create_it),
        "{what}: what the payer paid for the venue"
    );
    assert_eq!(
        for_the_venue, own.for_the_venue,
        "{what}: what the payer paid for the venue, against what the program takes from a trader \
         that pays for itself"
    );
    // Nothing more stayed on the pool than where the trader pays.
    assert_eq!(
        bench.account(&key).unwrap().lamports,
        own.the_pool_after,
        "{what}: the pool's account after the swap, against the same swap the trader paid for"
    );
    // The trader: the swap's amounts, and nothing else.
    assert_eq!(
        bench.account(&trader).unwrap().lamports,
        least,
        "{what}: the trader's wallet"
    );
    assert_eq!(
        (
            ran.outcome.token_delta(&ran.leg.source),
            ran.outcome.token_delta(&ran.leg.destination)
        ),
        (-i128::from(amount_in), i128::from(amount_out)),
        "{what}: given and received"
    );
    let made = bench.account(&accumulator).unwrap();
    assert_eq!(
        (made.owner, made.data.len()),
        (program::PROGRAM, ACCUMULATOR_LEN),
        "{what}"
    );
    // The compute of the payer's transfer: the runtime's own programs
    // burn the compute budget's instruction, and the transfer where there
    // is one; the leg declares the transfer over the trader's own leg.
    let the_runtimes = the_runtimes_own(&ran);
    assert_eq!(
        (own.the_runtimes, the_runtimes),
        (
            COMPUTE_BUDGET_INSTRUCTION_UNITS,
            COMPUTE_BUDGET_INSTRUCTION_UNITS + if sent > 0 { TRANSFER_UNITS } else { 0 }
        ),
        "{what}: what the runtime's own programs burnt, the trader paying and another wallet"
    );
    assert_eq!(
        u64::from(ran.leg.compute_units) - u64::from(own.declared),
        the_runtimes - COMPUTE_BUDGET_INSTRUCTION_UNITS,
        "{what}: declared for another payer over the trader's own, against what the transfer \
         burnt"
    );
    Paid {
        sent,
        for_the_venue: for_the_venue as u64,
        the_runtimes,
    }
}

/// **Another wallet pays what the venue charges too.** The program takes
/// the rent of the account it keeps of a trader's volume from the
/// trader's lamports, inside the swap that finds it missing. A leg built
/// for another payer has the payer create the account ahead of the swap,
/// by the program's own creation, which leaves an account that is there
/// as it is and takes nothing: so the leg carries it also for a caller
/// that does not hold the account, whether the chain has it or not.
///
/// Every recorded pool, each way it prices a swap (a buy with its spend
/// pinned, the same buy with its coins pinned, a sale), for a caller that
/// holds the account and one that does not, where the chain has none and
/// where another swap made it: the trader's wallet holds the least a
/// wallet can and is as it was after the swap; the payer pays the
/// account's rent where it was missing and nothing where it was there,
/// which is what the program takes from a trader that pays for itself on
/// the same state, to the lamport. A second swap by the same wallets, the
/// same way, costs the payer nothing for the venue: its accumulator has
/// counted a swap by then, and the creation a caller that does not hold
/// it still carries leaves it as it is to the byte
/// ([`another_wallet_pays`]).
#[test]
fn another_wallet_pays_what_the_venue_charges_too() {
    let (mut ran_all, mut created, mut found) = (0, 0, 0);
    let mut by_way = [0u32; 3];
    for (name, case, fresh) in recorded(CASES) {
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        let trader = fresh.trader;
        let payer = wallet(3);
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        for (at, way) in WAYS.into_iter().enumerate() {
            // Two million atoms, or a hundred million where a sale of
            // fewer is paid nothing.
            let sizes = [2_000_000, 100_000_000];
            for (knows, there) in [
                (Knows::Held, false),
                (Knows::Held, true),
                (Knows::NotHeld, false),
                (Knows::NotHeld, true),
            ] {
                let what = format!(
                    "{name}: {way:?}, the accumulator {knows:?} and {}",
                    if there { "there" } else { "not there" }
                );
                let mut bench = fresh.clone();
                bench.payer = payer;
                if there {
                    // Made by another wallet's transaction.
                    let mut other = bench.clone();
                    other.payer = wallet(5);
                    other
                        .send(&[trade::init_user_volume_accumulator(
                            &wallet(5),
                            &trader,
                            &accumulator,
                        )])
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    let made = other.account(&accumulator).unwrap();
                    bench.svm.set_account(accumulator, made).unwrap();
                }
                let pool = open(&bench, &case);
                let Some(first) = asked(&bench, &*pool, way, &sizes) else {
                    continue;
                };
                let paid = another_wallet_pays(&what, &case, &mut bench, &*pool, knows, &first);
                // No recorded pool lacks any of its rent: nothing is sent
                // it, and the runtime's own programs burn the compute
                // budget's instruction alone.
                assert_eq!((paid.sent, paid.the_runtimes), (0, 150), "{what}");
                assert_eq!(
                    paid.for_the_venue,
                    if there { 0 } else { rent },
                    "{what}: the accumulator's rent"
                );
                created += u32::from(!there);
                found += u32::from(there);
                // The swap after it, the same way, or the other where
                // the first left the pool nothing to trade that way: the
                // account is there, and the payer pays nothing for the
                // venue.
                let pool = open(&bench, &case);
                let again = asked(&bench, &*pool, way, &sizes)
                    .or_else(|| priced(&bench, &*pool, sizes[0]))
                    .unwrap_or_else(|| panic!("{what}: again: no swap either way"));
                let paid = another_wallet_pays(
                    &format!("{what}: again"),
                    &case,
                    &mut bench,
                    &*pool,
                    knows,
                    &again,
                );
                assert_eq!((paid.sent, paid.for_the_venue), (0, 0), "{what}: again");
                ran_all += 2;
                by_way[at] += 2;
            }
        }
    }
    println!(
        "{ran_all} swaps another wallet paid for ({by_way:?} by way): {created} created the \
         accumulator, {found} found it"
    );
    assert_eq!(
        (ran_all, by_way, created, found),
        (304, [96, 96, 112], 76, 76),
        "swaps another wallet paid for, by way (buys, pinned buys, sales), first swaps that \
         created the accumulator, that found it"
    );
}

/// **The account of a trader's volume, created over an address that
/// holds lamports alone, burns what the leg declares for it, at each
/// amount the contract's check probes** (`check::funded`). The check
/// builds the leg of a wallet's first swap, for the trader paying and for
/// another wallet, over the address holding nothing, a lamport, a lamport
/// short of the rent the leg declares there, the rent, and a lamport
/// more, and holds what it declares of rent there and that it declares
/// no less compute than over nothing. Here each of those legs is sent on
/// the bench with the address so: the swap is held to everything a swap
/// is held to, and the creation the leg sends first burns no more than
/// the leg declares more than where the account is there. A leg declares
/// a creation by what the caller holds at the address, 15,289 units where
/// nothing is and 18,779 where lamports are, and 1,500 for each try past
/// the first; a single number for both, 20,000, was 113 and 276 units
/// under the burn over lamports short of the rent at one try.
#[test]
fn the_volume_accumulator_burns_what_its_leg_declares_at_what_the_check_probes() {
    let mut held = (0, 0);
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
        let Some((input, amount, quoted)) =
            [pair.quote.mint, pair.base.mint]
                .into_iter()
                .find_map(|input| {
                    let amount = 1_000_000;
                    quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .ok()
                        .map(|quoted| (input, amount, quoted))
                })
        else {
            panic!("{name}: no swap of a million atoms either way");
        };
        let req = request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        let found = check::funded(&*pool, &req, &wallet(3), &fresh.chain(), &fresh.clock())
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        held = (held.0 + found.addresses, held.1 + found.created);
        for (who, payer) in [("the trader", trader), ("another wallet", wallet(3))] {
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
                let req = LegReq {
                    payer,
                    ..request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn)
                };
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
                let swap_alone = pool
                    .leg(&req, &there.chain(), &there.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .compute_units;
                if lamports > 0 {
                    let sent = solana_account::Account {
                        lamports,
                        ..Default::default()
                    };
                    bench.svm.set_account(accumulator, sent).unwrap();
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
                let declared = ran.leg.compute_units - swap_alone;
                let under = i64::from(declared) - i64::try_from(burnt).unwrap();
                assert!(under >= 0, "{what}: burnt {burnt} of {declared}");
                let entry = room.entry((who, state)).or_insert((i64::MAX, i64::MIN));
                *entry = (entry.0.min(under), entry.1.max(under));
            }
        }
    }
    println!("held by the check: {held:?}; under the number, by payer and state: {room:?}");
    // The check holds, on the fourteen pools, every address each leg of
    // the two payers names writable where nothing a program made is: the
    // account of the volume among them, for each payer, a creation.
    assert_eq!(
        held,
        (96, 28),
        "addresses the check held for the two payers, and creations"
    );
    // At each state, every amount alike, and on every pool: another
    // wallet's creation burns three units under its number, the trader's
    // 166, where lamports cover the rent some two thousand.
    assert_eq!(
        room.into_iter().collect::<Vec<_>>(),
        [
            (("another wallet", "nothing"), (3, 3)),
            (("another wallet", "short of the rent"), (3, 3)),
            (("another wallet", "the rent"), (1_981, 1_981)),
            (("the trader", "nothing"), (182, 182)),
            (("the trader", "short of the rent"), (182, 182)),
            (("the trader", "the rent"), (2_160, 2_160)),
        ],
        "by payer and what is at the address: the least and the most a creation burnt under \
         what its leg declares for it"
    );
}

/// **Lamports at the accumulator's address are counted for another payer
/// as for the trader.** Somebody sent the address a lamport, half a
/// million, the account's whole rent, and nine lamports more: the payer's
/// creation takes what the rent still lacks, to the lamport, and nothing
/// where it lacks nothing, for a caller that holds the address and one
/// that does not; the trader's wallet is as it was.
#[test]
fn lamports_at_the_accumulators_address_are_counted_for_another_payer() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let trader = fresh.trader;
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        for funded in [1, 500_000, rent, rent + 9] {
            for knows in [Knows::Held, Knows::NotHeld] {
                let what = format!(
                    "{name}: {funded} lamports at the accumulator, which the caller has {knows:?}"
                );
                let mut bench = fresh.clone();
                bench.payer = wallet(3);
                let sent = solana_account::Account {
                    lamports: funded,
                    ..Default::default()
                };
                bench.svm.set_account(accumulator, sent).unwrap();
                let pool = open(&bench, &case);
                let first = priced(&bench, &*pool, 1_000_000)
                    .unwrap_or_else(|| panic!("{what}: no swap either way"));
                let paid = another_wallet_pays(&what, &case, &mut bench, &*pool, knows, &first);
                assert_eq!(
                    (paid.sent, paid.for_the_venue),
                    (0, rent.saturating_sub(funded)),
                    "{what}"
                );
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 112, "first swaps another wallet paid for");
}

/// **A pool of an earlier, shorter layout has the payer send what its
/// account lacks.** The swap that finds such a pool short extends it, and
/// takes from the trader what the account then lacks of the rent of its
/// whole length. A leg built for another payer sends the account that
/// number first, by a transfer of the System program's, and the swap
/// takes nothing from the trader.
///
/// Written: each recorded pool of an earlier layout (211, 245 and 261
/// bytes), holding what it was recorded with, the rent of its whole
/// length, a lamport less, the rent of its own length, a lamport less
/// than that, a million lamports and one lamport. Each way the pool
/// prices a swap (a buy with its spend pinned, the same buy with its
/// coins pinned, a sale), for a caller that holds the trader's
/// accumulator and one that does not: what the payer sends is what the
/// program takes for the pool from a trader that pays for itself on the
/// same state, to the lamport, and the rent of the whole length less what
/// the account held; the account is of the whole length after, holding
/// that rent or what it held; the trader's wallet is as it was. A second
/// swap sends the pool nothing.
///
/// What is sent is a number and not a ceiling, so the leg needs the
/// chain's rate: a caller without the `Rent` sysvar is told its address
/// on a pool of an earlier layout, and has its leg on the pool once it is
/// of the whole length.
///
/// The transfer's compute is the leg's to declare, and it burns what the
/// leg declares for it: the System program, sent a transfer at the top
/// level, burns 150 units, which no line of the log says. A transaction
/// with the transfer burnt 300 units more than its programs logged, and
/// one without it 150, the compute budget's own instruction; and the leg
/// that sends the transfer declares 150 units more than the same swap's
/// leg the trader pays for, which declares what the leg without it does
/// ([`another_wallet_pays`]).
#[test]
fn a_short_pool_has_the_payer_send_what_its_account_lacks() {
    // A million atoms, or a hundred million where a sale of fewer is paid
    // nothing.
    const SIZES: [u64; 2] = [1_000_000, 100_000_000];
    let (mut ran_all, mut sent_some) = (0, 0);
    let mut by_way = [0u32; 3];
    let mut lengths = Vec::new();
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let account = fresh.account(&key).unwrap();
        if account.data.len() >= PoolState::LEN {
            continue;
        }
        lengths.push(account.data.len());
        let whole = fresh.svm.minimum_balance_for_rent_exemption(PoolState::LEN);
        let own = fresh
            .svm
            .minimum_balance_for_rent_exemption(account.data.len());
        for lamports in [
            account.lamports,
            whole,
            whole - 1,
            own,
            own - 1,
            1_000_000,
            1,
        ] {
            for (at, way) in WAYS.into_iter().enumerate() {
                for knows in [Knows::Held, Knows::NotHeld] {
                    let what = format!(
                        "{name}: {} bytes holding {lamports} lamports, {way:?}, the accumulator \
                         {knows:?}",
                        account.data.len()
                    );
                    let mut bench = fresh.clone();
                    bench.payer = wallet(3);
                    let mut short = account.clone();
                    short.lamports = lamports;
                    bench.svm.set_account(key, short).unwrap();
                    let pool = open(&bench, &case);
                    let Some(first) = asked(&bench, &*pool, way, &SIZES) else {
                        continue;
                    };
                    // Without the chain's rate there is no number to send.
                    let (amount_in, amount_out) = first.amounts;
                    let req = request(
                        &bench,
                        &*pool,
                        &first.input,
                        amount_in,
                        amount_out,
                        first.mode,
                    );
                    assert_eq!(
                        pool.leg(&req, &Without(bench.chain(), RENT_SYSVAR), &bench.clock()),
                        Err(Decline::NotHeld(RENT_SYSVAR)),
                        "{what}: without the Rent sysvar"
                    );
                    let paid = another_wallet_pays(&what, &case, &mut bench, &*pool, knows, &first);
                    let lacking = whole.saturating_sub(lamports);
                    assert_eq!(paid.sent, lacking, "{what}: what the payer sent the pool");
                    assert!(
                        paid.sent < whole,
                        "{what}: under the rent of the whole length"
                    );
                    // The transfer burns 150 units beside the compute
                    // budget's own 150, and nothing where none is sent.
                    assert_eq!(
                        paid.the_runtimes,
                        if lacking > 0 { 300 } else { 150 },
                        "{what}: what the runtime's own programs burnt"
                    );
                    let after = bench.account(&key).unwrap();
                    assert_eq!(after.data.len(), PoolState::LEN, "{what}: its length after");
                    assert_eq!(
                        after.lamports,
                        lamports.max(whole),
                        "{what}: its lamports after"
                    );
                    // The swap after it sends nothing, also for a caller
                    // without the chain's rate.
                    let pool = open(&bench, &case);
                    let again = asked(&bench, &*pool, way, &SIZES)
                        .unwrap_or_else(|| panic!("{what}: again: no swap that way"));
                    let (amount_in, amount_out) = again.amounts;
                    let req = request(
                        &bench,
                        &*pool,
                        &again.input,
                        amount_in,
                        amount_out,
                        again.mode,
                    );
                    let unrated = pool
                        .leg(&req, &Without(bench.chain(), RENT_SYSVAR), &bench.clock())
                        .unwrap_or_else(|decline| panic!("{what}: again: {decline}"));
                    assert_eq!(sent_to(&unrated, &key), 0, "{what}: again");
                    let paid = another_wallet_pays(
                        &format!("{what}: again"),
                        &case,
                        &mut bench,
                        &*pool,
                        knows,
                        &again,
                    );
                    assert_eq!(
                        (paid.sent, paid.for_the_venue, paid.the_runtimes),
                        (0, 0, 150),
                        "{what}: again"
                    );
                    assert_eq!(
                        bench.account(&key).unwrap().lamports,
                        after.lamports,
                        "{what}: again"
                    );
                    ran_all += 1;
                    by_way[at] += 1;
                    sent_some += u32::from(lacking > 0);
                }
            }
        }
    }
    lengths.sort_unstable();
    lengths.dedup();
    assert_eq!(
        lengths,
        [211, 245, 261],
        "the earlier layouts the cases hold"
    );
    println!(
        "{ran_all} swaps on a short pool another wallet paid for ({by_way:?} by way), {sent_some} \
         sent the pool lamports"
    );
    assert_eq!(
        (ran_all, by_way, sent_some),
        (140, [42, 42, 56], 100),
        "swaps on a short pool another wallet paid for, by way (buys, pinned buys, sales), of \
         which the payer sent the pool lamports"
    );
}

/// **A copy of a pool behind the chain has the payer send what the pool
/// no longer lacks, and never more than the rent of its account.** What a
/// leg sends is counted on the caller's copy of the pool's account, at
/// the rate of the caller's `Rent` sysvar, here the chain's. A pool's
/// account owes nothing but its rent, so the most a copy of it can say it
/// lacks is the rent of its whole length less the one lamport an account
/// holds at least.
///
/// Written: a pool of an earlier layout holding one lamport, opened by
/// the caller; then, on chain, a swap its trader pays for extends it and
/// brings it to its rent. A leg built from the caller's copy for another
/// payer still sends the rent less a lamport. The program keeps it on the
/// pool: the swap runs, the trader's wallet is as it was, and the payer
/// is out by that transfer, which the leg declares.
#[test]
fn a_copy_of_a_pool_behind_the_chain_sends_no_more_than_the_rent_of_its_account() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let account = fresh.account(&key).unwrap();
        if account.data.len() >= PoolState::LEN {
            continue;
        }
        let whole = fresh.svm.minimum_balance_for_rent_exemption(PoolState::LEN);
        let what = format!("{name}: a copy holding one lamport");
        let mut bench = fresh.clone();
        let mut short = account.clone();
        short.lamports = 1;
        bench.svm.set_account(key, short).unwrap();
        // The caller's copy.
        let copy = open(&bench, &case);
        // On chain, a swap by another wallet, which pays for itself,
        // extends the pool.
        let mut other = bench.as_wallet(5);
        let Asked {
            input,
            amounts: (_, quoted),
            ..
        } = priced(&other, &*copy, 1_000_000)
            .unwrap_or_else(|| panic!("{what}: no swap either way"));
        exact_in(&name, &case, &mut other, &input, 1_000_000);
        bench.svm = other.svm;
        let extended = bench.account(&key).unwrap();
        assert_eq!(
            (extended.data.len(), extended.lamports),
            (PoolState::LEN, whole),
            "{what}: the pool on chain"
        );
        // The leg of the copy, another wallet paying, for any payment.
        bench.payer = wallet(3);
        let trader = bench.trader;
        let side = copy.pair().side(&input).unwrap();
        bench
            .fund(&trader, &input, &side.token_program, 1_000_000)
            .unwrap();
        let before = bench.account(&trader).unwrap().lamports;
        let req = LegReq {
            amount_out: 1,
            ..request(&bench, &*copy, &input, 1_000_000, quoted, Mode::ExactIn)
        };
        let leg = copy
            .leg(&req, &bench.chain(), &bench.clock())
            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
        let sent = sent_to(&leg, &key);
        assert_eq!(sent, whole - 1, "{what}: what the copy says the pool lacks");
        assert!(sent < whole, "{what}: under the rent of the whole length");
        let accumulators = bench
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        assert_eq!(leg.payer_rent, sent + accumulators, "{what}: declared");
        declares_the_transfer(&what, &*copy, &req, &bench.chain(), &bench.clock(), &leg);
        let creations = creations(&bench, &leg);
        let outcome = bench
            .run(&leg)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let ran = Ran {
            leg,
            outcome,
            creations,
        };
        let received = ran.outcome.token_delta(&ran.leg.destination);
        assert!(received > 0, "{what}: received {received}");
        holds(
            &bench,
            &case,
            &*copy,
            &req,
            &ran,
            (1_000_000, received as u64),
        )
        .unwrap_or_else(|why| panic!("{what}: {why}"));
        // The transfer burnt 150 units beside the compute budget's own
        // 150, and the leg declared it.
        assert_eq!(
            (the_runtimes_own(&ran), the_runtimes_for(&ran.leg, &key)),
            (300, 300),
            "{what}: what the runtime's own programs burnt"
        );
        assert_eq!(
            lamports_beyond(&bench, &*copy, &req, &ran, (1_000_000, received as u64)),
            i128::from(sent + accumulators),
            "{what}: what the payer paid for the venue"
        );
        assert_eq!(
            bench.account(&key).unwrap().lamports,
            whole + sent,
            "{what}: the program keeps what the pool did not lack"
        );
        assert_eq!(
            bench.account(&trader).unwrap().lamports,
            before,
            "{what}: the trader's wallet"
        );
        ran_all += 1;
    }
    assert_eq!(ran_all, 4, "pools of an earlier layout");
}

/// A chain with one account answered otherwise: a caller's copy of it
/// that is not the chain's.
struct Instead<'a>(Chain<'a>, Address, Held);

impl Accounts for Instead<'_> {
    fn get(&self, key: &Address) -> Held {
        if *key == self.1 {
            self.2.clone()
        } else {
            self.0.get(key)
        }
    }
}

/// A caller's copy of the `Rent` sysvar that says `rate` lamports a byte:
/// the chain's own bytes, whose threshold is one, with another rate.
fn rent_copy(bench: &Bench, rate: u64) -> Held {
    rent_copy_of(bench, |data| data[..8].copy_from_slice(&rate.to_le_bytes()))
}

/// A caller's copy of the `Rent` sysvar that is the chain's own bytes,
/// whose threshold is one, as `change` leaves them.
fn rent_copy_of(bench: &Bench, change: impl FnOnce(&mut Vec<u8>)) -> Held {
    let account = bench.account(&RENT_SYSVAR).unwrap();
    assert_eq!(
        account.data[8..16],
        1.0f64.to_le_bytes(),
        "the threshold of the bench's Rent sysvar"
    );
    let mut data = account.data.clone();
    change(&mut data);
    Held::Present(dad_venue::Account {
        data: Arc::from(data),
        owner: account.owner,
        lamports: account.lamports,
    })
}

/// What a leg came to on a chain that is not the one it was built from.
#[derive(Debug, PartialEq, Eq)]
struct Came {
    /// How the trader's wallet moved, in lamports.
    trader: i128,
    /// What the payer paid for the venue ([`lamports_beyond`]).
    payer: i128,
    /// How the pool's account moved, in lamports.
    pool: i128,
    /// What the swap took and paid.
    amounts: (i128, i128),
    /// What the runtime's own programs burnt in the transaction: the
    /// compute budget's instruction, and the payer's transfer where the
    /// leg sends one ([`the_runtimes_for`]).
    the_runtimes: u64,
}

/// **What `leg` comes to on the chain the bench holds, for a trader whose
/// wallet holds `lamports`**: the trader is given the input the swap
/// takes, and the leg is run. `Err` with the runtime's word where it is
/// refused. The bench is left as it was.
fn comes_to(
    bench: &Bench,
    pool: &dyn Pool,
    req: &LegReq,
    leg: &Leg,
    lamports: u64,
) -> Result<Came, String> {
    let mut bench = bench.clone();
    let (trader, key) = (bench.trader, pool.key());
    let side = pool.pair().side(&req.input).unwrap();
    bench.fund(&trader, &req.input, &side.token_program, req.max_in())?;
    let mut wallet_of_the_trader = bench.account(&trader).unwrap();
    wallet_of_the_trader.lamports = lamports;
    bench.svm.set_account(trader, wallet_of_the_trader).unwrap();
    let before = bench.account(&key).unwrap().lamports;
    let creations = creations(&bench, leg);
    let outcome = bench.run(leg)?;
    let ran = Ran {
        leg: leg.clone(),
        outcome,
        creations,
    };
    // Its creations are the leg's, and burn as any creation.
    proof::creations_burn_to_the_unit(&bench, &ran)
        .unwrap_or_else(|why| panic!("the creations beside the swap: {why}"));
    let given = -ran.outcome.token_delta(&leg.source);
    let received = ran.outcome.token_delta(&leg.destination);
    Ok(Came {
        trader: i128::from(bench.account(&trader).unwrap().lamports) - i128::from(lamports),
        payer: lamports_beyond(&bench, pool, req, &ran, (given as u64, received as u64)),
        pool: i128::from(bench.account(&key).unwrap().lamports) - i128::from(before),
        amounts: (given, received),
        the_runtimes: the_runtimes_own(&ran),
    })
}

/// The System program's own error for a transfer of more lamports than
/// its sender holds.
const NOT_THE_LAMPORTS: u32 = 1;

/// The program's `close_user_volume_accumulator`, which no leg carries: a
/// wallet closes the account the program keeps of its volume, and is paid
/// its rent back.
fn close_user_volume_accumulator(trader: &Address, accumulator: &Address) -> Instruction {
    Instruction {
        program_id: program::PROGRAM,
        accounts: vec![
            AccountMeta::new(*trader, true),
            AccountMeta::new(*accumulator, false),
            AccountMeta::new_readonly(program::EVENT_AUTHORITY, false),
            AccountMeta::new_readonly(program::PROGRAM, false),
        ],
        data: vec![249, 69, 164, 218, 150, 103, 84, 138],
    }
}

/// **An accumulator closed since the caller's copy of it is paid for by
/// the trader, or the swap is refused.** A leg for another payer carries
/// the accumulator's creation unless the caller holds one that is there.
/// A wallet can close its accumulator, by the program's own instruction,
/// and a caller's copy of the account is then behind the chain: its leg
/// carries no creation, and the swap makes the account again out of the
/// trader's lamports, as it does for a trader that pays for itself.
///
/// Every recorded pool, each way it prices a swap. The caller holds the
/// trader's accumulator, which is there; the trader closes it, and is
/// paid its rent back. The leg built from the caller's copy for another
/// payer runs nothing ahead of the swap and declares no rent. On the
/// chain, with lamports in the trader's wallet, the swap runs, takes and
/// pays what was quoted, and takes the accumulator's rent, 1,346,200
/// lamports, from the trader: the payer pays nothing for the venue. With
/// the least a wallet can hold in it, the swap is refused: the System
/// program has not the lamports to move, inside the venue's instruction.
///
/// A caller that does not hold the account has the creation in its leg
/// ([`another_wallet_pays_what_the_venue_charges_too`]), and the same
/// chain costs the trader nothing.
#[test]
fn an_accumulator_closed_since_the_callers_copy_is_paid_for_by_the_trader() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let trader = fresh.trader;
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        assert_eq!(rent, 1_346_200, "{name}");
        let least = fresh.svm.minimum_balance_for_rent_exemption(0);
        // The caller's copy: the accumulator is there.
        let mut copy = fresh.clone();
        copy.payer = wallet(3);
        copy.send(&[trade::init_user_volume_accumulator(
            &wallet(3),
            &trader,
            &accumulator,
        )])
        .unwrap_or_else(|why| panic!("{name}: {why}"));
        // The chain: the trader has closed it since, and has its rent.
        let mut chain = copy.clone();
        chain.payer = trader;
        let closed = chain
            .send(&[close_user_volume_accumulator(&trader, &accumulator)])
            .unwrap_or_else(|why| panic!("{name}: the program's own close: {why}"));
        assert_eq!(chain.account(&accumulator), None, "{name}: closed");
        assert_eq!(
            closed.lamport_delta(&trader),
            i128::from(rent) - i128::from(closed.fee),
            "{name}: the rent, back to the trader"
        );
        chain.payer = wallet(3);
        let pool = open(&copy, &case);
        for way in WAYS {
            let Some(swap) = asked(&copy, &*pool, way, &[1_000_000, 100_000_000]) else {
                continue;
            };
            let what = format!("{name}: {way:?}");
            let (amount_in, amount_out) = swap.amounts;
            let req = request(&copy, &*pool, &swap.input, amount_in, amount_out, swap.mode);
            assert_ne!(req.payer, req.trader, "{what}");
            let leg = pool
                .leg(&req, &copy.chain(), &copy.clock())
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            assert!(leg.before.is_empty(), "{what}: nothing ahead of the swap");
            assert_eq!(leg.payer_rent, 0, "{what}: declared");
            // For a caller that does not hold it, the creation is there.
            let unknown = leg_for(&copy, &*pool, &req, Knows::NotHeld).unwrap();
            assert_eq!(
                unknown.before,
                [trade::init_user_volume_accumulator(
                    &wallet(3),
                    &trader,
                    &accumulator
                )],
                "{what}: a caller that does not hold it"
            );
            // Neither leg sends the pool a transfer: the runtime's own
            // programs burn the compute budget's instruction and no more.
            assert_eq!(
                (
                    the_runtimes_for(&unknown, &pool.key()),
                    the_runtimes_for(&leg, &pool.key())
                ),
                (150, 150),
                "{what}"
            );
            assert_eq!(
                comes_to(&chain, &*pool, &req, &unknown, least),
                Ok(Came {
                    trader: 0,
                    payer: i128::from(rent),
                    pool: 0,
                    amounts: (i128::from(amount_in), i128::from(amount_out)),
                    the_runtimes: 150,
                }),
                "{what}: a caller that does not hold it"
            );
            // With lamports, the trader pays the account's rent.
            assert_eq!(
                comes_to(&chain, &*pool, &req, &leg, TRADER_LAMPORTS),
                Ok(Came {
                    trader: -i128::from(rent),
                    payer: 0,
                    pool: 0,
                    amounts: (i128::from(amount_in), i128::from(amount_out)),
                    the_runtimes: 150,
                }),
                "{what}: a trader with lamports"
            );
            // Each of the two legs declares what the trader's own leg
            // declares on the same accounts: neither sends a transfer.
            declares_the_transfer(&what, &*pool, &req, &copy.chain(), &copy.clock(), &leg);
            declares_the_transfer(
                &format!("{what}: a caller that does not hold it"),
                &*pool,
                &req,
                &Without(copy.chain(), accumulator),
                &copy.clock(),
                &unknown,
            );
            ran_all += 1;
            // With the least a wallet holds, the swap is refused.
            let why = comes_to(&chain, &*pool, &req, &leg, least)
                .err()
                .unwrap_or_else(|| panic!("{what}: ran for a trader with nothing to pay it"));
            assert!(
                is_the_venues(&why, &SYSTEM_PROGRAM, NOT_THE_LAMPORTS),
                "{what}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!(
        (ran_all, refused),
        (38, 38),
        "swaps that took the accumulator's rent from the trader, swaps refused"
    );
}

/// **A copy of the `Rent` sysvar under the chain's rate leaves the rest
/// to the trader, or the swap is refused.** What a leg sends a pool of an
/// earlier layout is counted at the rate of the caller's copy of the
/// sysvar. A copy from before the rate rose says less than the chain: the
/// payer sends less than the pool lacks, and the swap takes the rest from
/// the trader.
///
/// Written: each recorded pool of an earlier layout holding one lamport,
/// and holding 100,000 lamports less than the rent of its whole length;
/// the trader's accumulator there, and held; a copy of the sysvar at
/// 3,480 lamports a byte, where the chain's says 5,080. The leg sends the
/// rent of the whole length at 3,480 less what the account holds, or
/// nothing. On the chain, with lamports in the trader's wallet, the swap
/// runs and takes from it what the pool still lacks: 664,000 lamports on
/// the pool that held one, its 415 bytes at the 1,600 lamports a byte the
/// copy is short by, and 100,000 on the other, which the copy says lacks
/// nothing. With the least a wallet can hold in it, 650,240 lamports, the
/// swap is refused: by the System program inside the venue's instruction,
/// which has not the 664,000 lamports to move, and by the runtime, which
/// does not leave a wallet the 100,000 would take under its rent.
#[test]
fn a_copy_of_the_rent_sysvar_under_the_chains_leaves_the_rest_to_the_trader() {
    let (mut ran_all, mut refused, mut transfers) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let account = fresh.account(&key).unwrap();
        if account.data.len() >= PoolState::LEN {
            continue;
        }
        assert_eq!(
            rent::lamports_per_byte(&fresh.account(&RENT_SYSVAR).unwrap().data),
            Some(5_080),
            "{name}: the chain's rate"
        );
        let whole = fresh.svm.minimum_balance_for_rent_exemption(PoolState::LEN);
        let at_the_copys = rent::exempt(PoolState::LEN, 3_480);
        assert_eq!(whole - at_the_copys, 664_000, "{name}");
        let least = fresh.svm.minimum_balance_for_rent_exemption(0);
        assert_eq!(least, 650_240, "{name}");
        let trader = fresh.trader;
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        for (lamports, the_traders) in [(1, 664_000), (whole - 100_000, 100_000)] {
            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let mut short = account.clone();
            short.lamports = lamports;
            bench.svm.set_account(key, short).unwrap();
            bench
                .send(&[trade::init_user_volume_accumulator(
                    &wallet(3),
                    &trader,
                    &accumulator,
                )])
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            let pool = open(&bench, &case);
            for way in WAYS {
                let Some(swap) = asked(&bench, &*pool, way, &[1_000_000, 100_000_000]) else {
                    continue;
                };
                let what = format!("{name}: holding {lamports} lamports, {way:?}");
                let (amount_in, amount_out) = swap.amounts;
                let req = request(
                    &bench,
                    &*pool,
                    &swap.input,
                    amount_in,
                    amount_out,
                    swap.mode,
                );
                let behind = Instead(bench.chain(), RENT_SYSVAR, rent_copy(&bench, 3_480));
                let leg = pool
                    .leg(&req, &behind, &bench.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                let sent = sent_to(&leg, &key);
                assert_eq!(sent, at_the_copys.saturating_sub(lamports), "{what}: sent");
                assert_eq!(leg.payer_rent, sent, "{what}: declared");
                assert_eq!(
                    whole - lamports - sent,
                    the_traders,
                    "{what}: what the pool still lacks"
                );
                // The transfer burns 150 units beside the compute
                // budget's own 150, and nothing where none is sent.
                let the_runtimes = the_runtimes_for(&leg, &key);
                assert_eq!(
                    the_runtimes,
                    if sent > 0 { 300 } else { 150 },
                    "{what}: what the runtime's own programs burn"
                );
                assert_eq!(
                    comes_to(&bench, &*pool, &req, &leg, TRADER_LAMPORTS),
                    Ok(Came {
                        trader: -i128::from(the_traders),
                        payer: i128::from(sent),
                        pool: i128::from(whole - lamports),
                        amounts: (i128::from(amount_in), i128::from(amount_out)),
                        the_runtimes,
                    }),
                    "{what}: a trader with lamports"
                );
                declares_the_transfer(&what, &*pool, &req, &behind, &bench.clock(), &leg);
                transfers += u32::from(sent > 0);
                ran_all += 1;
                let why = comes_to(&bench, &*pool, &req, &leg, least)
                    .err()
                    .unwrap_or_else(|| panic!("{what}: ran for a trader with nothing to pay it"));
                // The least a wallet holds is under the 664,000 lamports:
                // the System program has not the lamports to move. It is
                // over the 100,000, and what would be left of it is under
                // a wallet's rent: the runtime refuses the transaction
                // for its second account, the trader.
                assert!(
                    if the_traders > least {
                        is_the_venues(&why, &SYSTEM_PROGRAM, NOT_THE_LAMPORTS)
                    } else {
                        why.starts_with("InsufficientFundsForRent { account_index: 1 }")
                    },
                    "{what}: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(
        (ran_all, refused, transfers),
        (20, 20, 10),
        "swaps that took the rest from the trader, swaps refused, swaps whose leg sent the pool \
         a transfer"
    );
}

/// **A copy of the `Rent` sysvar above the chain's rate has the payer
/// send what the pool does not lack, as far as the highest rate mainnet
/// has charged; above that rate there is no leg.** What a leg sends a
/// pool of an earlier layout is counted at the rate of the caller's copy
/// of the sysvar, and the program keeps on the pool what it is sent. A
/// copy that says more than the chain has the payer send the difference,
/// on the 415 bytes of the pool's rent; the reader of the sysvar gives no
/// rate above 6,960 lamports a byte, and the leg is declined, whoever
/// pays.
///
/// Each recorded pool of an earlier layout, as recorded, where it holds
/// the rent of its own length at 6,960 a byte and lacks nothing at the
/// chain's 5,080, and written to hold one lamport; the trader's
/// accumulator there, and held; each way the pool prices a swap:
///
/// - a copy at 6,961, and one at 1,000,000,000: no leg, for another payer
///   and for the trader, declined in the words of a rate above the
///   highest mainnet has charged, and not as a sysvar that does not read.
///   The other two copies that give no rate are declined each in its own
///   words: one whose threshold is one and a half, and one a byte short
///   of the sysvar;
/// - a copy at 6,960: the leg sends the rent of the whole length at that
///   rate, 2,888,400 lamports, less what the account holds. On the chain
///   the swap runs, the trader's wallet, holding the least a wallet can,
///   is as it was, the payer is out by what it sent, and the pool keeps
///   it. On the pools as recorded that is 180,960, 292,320 and 528,960
///   lamports, by their length, none of which they lacked: the most a
///   wrong copy of the sysvar costs the payer on them. On the pool that
///   held one lamport it is 780,200 lamports more than the pool lacked,
///   415 bytes at the 1,880 between the two rates: the most it costs on
///   any.
#[test]
fn a_copy_of_the_rent_sysvar_over_the_chains_sends_no_more_than_the_highest_rate_says() {
    // Three reasons a sysvar gives no rate, three sentences.
    let (above, threshold, not_the_sysvar) = (
        "the Rent sysvar's rate is above the highest mainnet has charged, \
         LAMPORTS_PER_BYTE_CEILING",
        "the Rent sysvar's threshold is neither one nor two",
        "the Rent sysvar does not read",
    );
    assert_eq!(
        [
            NoRate::AboveTheCeiling.reason(),
            NoRate::Threshold.reason(),
            NoRate::NotTheSysvar.reason()
        ],
        [above, threshold, not_the_sysvar]
    );
    let (mut ran_all, mut declined) = (0, 0);
    let mut as_recorded = std::collections::BTreeMap::new();
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let account = fresh.account(&key).unwrap();
        if account.data.len() >= PoolState::LEN {
            continue;
        }
        let whole = fresh.svm.minimum_balance_for_rent_exemption(PoolState::LEN);
        let at_the_highest = rent::exempt(PoolState::LEN, rent::LAMPORTS_PER_BYTE_CEILING);
        assert_eq!(
            (rent::LAMPORTS_PER_BYTE_CEILING, at_the_highest, whole),
            (6_960, 2_888_400, 2_108_200),
            "{name}"
        );
        assert_eq!(
            account.lamports,
            rent::exempt(account.data.len(), 6_960),
            "{name}: the rent of its own length at 6,960 a byte"
        );
        let least = fresh.svm.minimum_balance_for_rent_exemption(0);
        let trader = fresh.trader;
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        for lamports in [account.lamports, 1] {
            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let mut short = account.clone();
            short.lamports = lamports;
            bench.svm.set_account(key, short).unwrap();
            bench
                .send(&[trade::init_user_volume_accumulator(
                    &wallet(3),
                    &trader,
                    &accumulator,
                )])
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            let pool = open(&bench, &case);
            for way in WAYS {
                let Some(swap) = asked(&bench, &*pool, way, &[1_000_000, 100_000_000]) else {
                    continue;
                };
                let what = format!("{name}: holding {lamports} lamports, {way:?}");
                let (amount_in, amount_out) = swap.amounts;
                let req = request(
                    &bench,
                    &*pool,
                    &swap.input,
                    amount_in,
                    amount_out,
                    swap.mode,
                );
                let the_traders_own = LegReq {
                    payer: trader,
                    ..req
                };
                // Above the highest rate: no leg, whoever pays. And none
                // on the two other copies that give no rate, each
                // declined in the words of its reason.
                for (copy, held, said) in [
                    ("at 6,961", rent_copy(&bench, 6_961), above),
                    ("at 1,000,000,000", rent_copy(&bench, 1_000_000_000), above),
                    (
                        "with a threshold of one and a half",
                        rent_copy_of(&bench, |data| {
                            data[8..16].copy_from_slice(&1.5f64.to_le_bytes())
                        }),
                        threshold,
                    ),
                    (
                        "a byte short",
                        rent_copy_of(&bench, |data| data.truncate(16)),
                        not_the_sysvar,
                    ),
                ] {
                    let no_rate = Instead(bench.chain(), RENT_SYSVAR, held);
                    for req in [req, the_traders_own] {
                        assert_eq!(
                            pool.leg(&req, &no_rate, &bench.clock()),
                            Err(Decline::Config(said)),
                            "{what}: a copy {copy}, {} paying",
                            req.payer
                        );
                        declined += 1;
                    }
                }
                // At it: what the copy says, which the program keeps.
                let at_it = Instead(bench.chain(), RENT_SYSVAR, rent_copy(&bench, 6_960));
                let leg = pool
                    .leg(&req, &at_it, &bench.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                let sent = sent_to(&leg, &key);
                assert_eq!(sent, at_the_highest - lamports, "{what}: sent");
                assert_eq!(leg.before.len(), 1, "{what}: the transfer, and no other");
                assert_eq!(leg.payer_rent, sent, "{what}: declared");
                assert_eq!(
                    comes_to(&bench, &*pool, &req, &leg, least),
                    Ok(Came {
                        trader: 0,
                        payer: i128::from(sent),
                        pool: i128::from(sent),
                        amounts: (i128::from(amount_in), i128::from(amount_out)),
                        // The compute budget's instruction and the
                        // payer's transfer.
                        the_runtimes: 300,
                    }),
                    "{what}: a copy at 6,960"
                );
                assert_eq!(the_runtimes_for(&leg, &key), 300, "{what}");
                declares_the_transfer(&what, &*pool, &req, &at_it, &bench.clock(), &leg);
                // What of it the pool did not lack.
                let over = sent - whole.saturating_sub(lamports);
                if lamports == 1 {
                    assert_eq!(over, 780_200, "{what}: more than the pool lacked");
                } else {
                    assert_eq!(over, sent, "{what}: the pool lacked nothing");
                    let before = as_recorded.insert(account.data.len(), sent);
                    assert!(before.is_none_or(|before| before == sent), "{what}");
                }
                ran_all += 1;
            }
        }
    }
    assert_eq!(
        as_recorded.into_iter().collect::<Vec<_>>(),
        [(211, 528_960), (245, 292_320), (261, 180_960)],
        "what a copy at 6,960 sends the pools as recorded, by their length"
    );
    assert_eq!(
        (ran_all, declined),
        (20, 160),
        "swaps a copy at the highest rate had the payer overpay, legs declined on a copy that \
         gives no rate"
    );
}

/// **A wallet that pays and receives pays what the venue charges.** What
/// a leg has paid ahead of the swap follows who pays, and not who
/// receives: a payer that is also the recipient, and is not the trader,
/// pays as any other payer does.
///
/// Every recorded pool, each way it prices a swap, for a caller that
/// holds the trader's accumulator and one that does not; the pools of an
/// earlier layout written to hold one lamport. The trader's wallet holds
/// the least a wallet can and is as it was; the payer pays the
/// accumulator's rent, and what the pool lacks, which the pool gains; the
/// swap takes what was quoted from the trader's token account and pays it
/// into the payer's.
#[test]
fn a_wallet_that_pays_and_receives_pays_what_the_venue_charges() {
    let (mut ran_all, mut sent_some) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let account = fresh.account(&key).unwrap();
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        let least = fresh.svm.minimum_balance_for_rent_exemption(0);
        let mut bench = fresh.clone();
        bench.payer = wallet(3);
        let mut lacking = 0;
        if account.data.len() < PoolState::LEN {
            let mut short = account.clone();
            short.lamports = 1;
            bench.svm.set_account(key, short).unwrap();
            lacking = fresh.svm.minimum_balance_for_rent_exemption(PoolState::LEN) - 1;
        }
        let pool = open(&bench, &case);
        for way in WAYS {
            let Some(swap) = asked(&bench, &*pool, way, &[1_000_000, 100_000_000]) else {
                continue;
            };
            let (amount_in, amount_out) = swap.amounts;
            let req = LegReq {
                recipient: wallet(3),
                ..request(
                    &bench,
                    &*pool,
                    &swap.input,
                    amount_in,
                    amount_out,
                    swap.mode,
                )
            };
            assert_eq!((req.payer, req.recipient), (wallet(3), wallet(3)), "{name}");
            assert_ne!(req.trader, req.payer, "{name}");
            for knows in [Knows::Held, Knows::NotHeld] {
                let what = format!("{name}: {way:?}, the accumulator {knows:?}");
                let leg = leg_for(&bench, &*pool, &req, knows)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                assert_eq!(sent_to(&leg, &key), lacking, "{what}: sent");
                assert_eq!(
                    leg.before.len(),
                    1 + usize::from(lacking > 0),
                    "{what}: the instructions before the swap"
                );
                assert_eq!(leg.payer_rent, lacking + rent, "{what}: declared");
                // The transfer burns 150 units beside the compute
                // budget's own 150, and nothing where none is sent.
                let the_runtimes = the_runtimes_for(&leg, &key);
                assert_eq!(
                    the_runtimes,
                    if lacking > 0 { 300 } else { 150 },
                    "{what}: what the runtime's own programs burn"
                );
                assert_eq!(
                    comes_to(&bench, &*pool, &req, &leg, least),
                    Ok(Came {
                        trader: 0,
                        payer: i128::from(lacking + rent),
                        pool: i128::from(lacking),
                        amounts: (i128::from(amount_in), i128::from(amount_out)),
                        the_runtimes,
                    }),
                    "{what}"
                );
                match knows {
                    Knows::Held => declares_the_transfer(
                        &what,
                        &*pool,
                        &req,
                        &bench.chain(),
                        &bench.clock(),
                        &leg,
                    ),
                    Knows::NotHeld => declares_the_transfer(
                        &what,
                        &*pool,
                        &req,
                        &Without(
                            bench.chain(),
                            program::user_volume_accumulator(&req.trader).unwrap(),
                        ),
                        &bench.clock(),
                        &leg,
                    ),
                }
                ran_all += 1;
                sent_some += u32::from(lacking > 0);
            }
        }
    }
    assert_eq!(
        (ran_all, sent_some),
        (76, 20),
        "swaps a wallet paid for and received, of which it sent the pool lamports"
    );
}

/// **Another wallet pays**: the fee, the token accounts and the account
/// the venue keeps of the trader's volume are the payer's, the swap's
/// amounts the trader's, and the two of them are the only signers.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let rent = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        for input in [pair.quote.mint, pair.base.mint] {
            let amount = 2_000_000;
            if quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_err() {
                continue;
            }
            let mut bench = fresh.clone();
            bench.payer = dad_conformance::bench::wallet(3);
            let done = exact_in(&name, &case, &mut bench, &input, amount);
            assert_ne!(done.req.payer, done.req.trader);
            assert_eq!(
                done.ran.outcome.signers,
                [bench.payer, bench.trader],
                "{name}"
            );
            assert_eq!(
                done.ran.leg.payer_rent, rent,
                "{name}: the payer creates the accumulator"
            );
            assert_eq!(
                done.ran.outcome.lamport_delta(&bench.trader),
                0,
                "{name}: the trader's lamports"
            );
            // No recorded pool lacks any of its rent: the leg sends no
            // transfer, declares none, and the runtime's own programs
            // burnt the compute budget's instruction and no more.
            assert_eq!(
                (
                    sent_to(&done.ran.leg, &pool.key()),
                    the_runtimes_own(&done.ran)
                ),
                (0, COMPUTE_BUDGET_INSTRUCTION_UNITS),
                "{name}: sent the pool, and what the runtime's own programs burnt"
            );
            declares_the_transfer(
                &name,
                &*pool,
                &done.req,
                &fresh.chain(),
                &fresh.clock(),
                &done.ran.leg,
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 24, "swaps another wallet paid for");
}

/// A leg's text as it was before a leg said what of its rent it pays
/// ahead of the swap: the digest below is of the module before that, and
/// the field is held on its own.
fn before_ahead(leg: &Result<dad_venue::Leg, dad_venue::Decline>) -> String {
    let text = format!("{leg:?}");
    match text.find(", rent_ahead: ") {
        Some(at) => {
            let rest = &text[at + 2..];
            let end = rest.find(", ").map_or(rest.len(), |end| end + 2);
            format!("{}, {}", &text[..at], &rest[end..])
        }
        None => text,
    }
}

/// **A leg the trader pays for itself is, to the byte, what it was before
/// another payer was made to pay what the venue charges.** Every recorded
/// pool, and each pool of an earlier layout with its account written a
/// lamport short of the rent of its whole length, at the rent of its own
/// and holding one lamport; for a caller that holds no accumulator, one
/// whose address was sent lamports, one that is there, one it does not
/// hold, and for a caller without the `Rent` sysvar; each way, in each
/// mode, for the trader and for another wallet. The digest of the legs,
/// and of the declines where there is none, is the one of the module
/// before that change.
#[test]
fn a_leg_the_trader_pays_for_is_to_the_byte_what_it_was() {
    let mut said = Vec::new();
    let mut legs = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let account = fresh.account(&key).unwrap();
        let trader = fresh.trader;
        let accumulator = program::user_volume_accumulator(&trader).unwrap();
        let rent = |len: usize| fresh.svm.minimum_balance_for_rent_exemption(len);
        let mut held = vec![account.lamports];
        if account.data.len() < PoolState::LEN {
            held.extend([rent(PoolState::LEN) - 1, rent(account.data.len()), 1]);
        }
        for lamports in held {
            let mut bench = fresh.clone();
            let mut written = account.clone();
            written.lamports = lamports;
            bench.svm.set_account(key, written).unwrap();
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let mut funded = bench.clone();
            let sent = solana_account::Account {
                lamports: 500_000,
                ..Default::default()
            };
            funded.svm.set_account(accumulator, sent).unwrap();
            let mut there = bench.clone();
            let made = solana_account::Account {
                lamports: rent(ACCUMULATOR_LEN),
                data: vec![0; ACCUMULATOR_LEN],
                owner: program::PROGRAM,
                ..Default::default()
            };
            there.svm.set_account(accumulator, made).unwrap();
            let no_accumulator = Without(bench.chain(), accumulator);
            let no_rent = Without(bench.chain(), RENT_SYSVAR);
            let (absent, funded, there) = (bench.chain(), funded.chain(), there.chain());
            let callers: [&dyn Accounts; 5] = [&absent, &funded, &there, &no_accumulator, &no_rent];
            for (holding, chain) in callers.into_iter().enumerate() {
                for input in [pair.quote.mint, pair.base.mint] {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        for recipient in [trader, ANOTHER] {
                            let req = LegReq {
                                recipient,
                                slippage_bps: 50,
                                ..request(&bench, &*pool, &input, 1_000_000, 2_000, mode)
                            };
                            assert_eq!(req.payer, req.trader, "{name}");
                            let leg = pool.leg(&req, chain, &bench.clock());
                            legs += u32::from(leg.is_ok());
                            if let Ok(leg) = &leg {
                                // What a trader paying for itself pays
                                // ahead of the swap: the accumulator where
                                // it is created first, and nothing else.
                                dad_venue::check::rent_ahead_fits(&name.to_string(), leg).unwrap();
                                let ahead = match holding {
                                    // Read absent, or not held: created
                                    // first.
                                    0 | 3 => Some(rent(ACCUMULATOR_LEN)),
                                    1 => Some(rent(ACCUMULATOR_LEN) - 500_000),
                                    2 => Some(0),
                                    // No `Rent` sysvar: read absent, it is
                                    // created first, at the ceiling's rate.
                                    _ => Some(dad_token::rent::exempt(
                                        ACCUMULATOR_LEN,
                                        dad_token::rent::LAMPORTS_PER_BYTE_CEILING,
                                    )),
                                };
                                if let Some(ahead) = ahead {
                                    assert_eq!(leg.rent_ahead, ahead, "{name} {holding}");
                                }
                            }
                            said.extend(
                                format!("{name} {lamports} {holding} {}\n", before_ahead(&leg))
                                    .into_bytes(),
                            );
                        }
                    }
                }
            }
        }
    }
    let digest: String = dad_conformance::case::sha256(&said)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    println!("{legs} legs, {} bytes said: {digest}", said.len());
    assert_eq!(legs, 780, "legs built");
    assert_eq!(
        digest, "500300e4d0bd5e819433ea897482553fe61dd7d63bbbc708b5e4b6711547e360",
        "the legs a trader pays for itself"
    );
}

/// **A sale is paid out of what the vault holds of the pool's own, not out
/// of the reserve it is priced on.** On pools whose effective reserve is
/// more than their vault: the largest sale the module prices is the
/// largest the program pays, found on the program itself, and it pays the
/// quote to the atom; one atom of base more and the module has no depth
/// and the program refuses. The fees a vault holds until they are swept
/// are not the pool's to pay with: the edge is where the vault less them
/// says, on pools that hold some.
#[test]
fn the_largest_sale_a_vault_pays_is_the_largest_the_module_prices() {
    let (mut edges, mut uncapped, mut holding_fees) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let base = pair.base.mint;
        let priced =
            |sold: u64| quote(&fresh, &*pool, &base, sold, Mode::ExactIn, Walk::WIDEST).is_ok();
        let pays = |sold: u64| {
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &base, sold, 1, Mode::ExactIn);
            swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{name}: {sold}: {decline}"))
                .outcome
                .is_ok()
        };
        // The largest of each, by halving. A pool priced on its vault
        // alone pays any sale a balance can hold.
        let most = u64::MAX / 4;
        let largest = |holds: &dyn Fn(u64) -> bool| {
            let (mut yes, mut no) = (0u64, most);
            while no - yes > 1 {
                let middle = yes + (no - yes) / 2;
                if holds(middle) {
                    yes = middle;
                } else {
                    no = middle;
                }
            }
            yes
        };
        let on_chain = state(&fresh, &pool.key());
        if on_chain.virtual_quote_reserves.unwrap_or(0) <= 0 {
            uncapped += 1;
            continue;
        }
        assert!(!priced(most) && !pays(most), "{name}");
        let last = largest(&priced);
        assert!(last > 0, "{name}: no sale is priced");
        assert_eq!(largest(&pays), last, "{name}: the largest sale");
        let mut bench = fresh.clone();
        let done = exact_in(&name, &case, &mut bench, &base, last);
        assert_eq!(
            quote(&fresh, &*pool, &base, last + 1, Mode::ExactIn, Walk::WIDEST),
            Err(Refusal::NoDepth),
            "{name}"
        );
        // What the pool tells a sale can be paid out of is where the
        // program stops: the largest sale takes out of the quote vault
        // exactly that, what the curve gives less the liquidity providers'
        // share that stays in the vault; one atom more of sale would take
        // more.
        let reserves = PumpSwapPool::at(pool.key(), &fresh.chain())
            .unwrap()
            .tracked_reserves(&fresh.chain())
            .unwrap();
        let (data, _) = event(&done.ran.outcome.logs);
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        let (out, lp, lp_bps) = (word(64), word(80), word(72));
        assert_eq!(
            out - lp,
            reserves.payable,
            "{name}: what the largest sale takes"
        );
        let gross = (u128::from(reserves.quote) * u128::from(last + 1)
            / (u128::from(reserves.base) + u128::from(last + 1))) as u64;
        let share = (u128::from(gross) * u128::from(lp_bps)).div_ceil(10_000) as u64;
        assert!(
            gross - share > reserves.payable,
            "{name}: an atom more of sale takes {} of {}",
            gross - share,
            reserves.payable
        );
        let why = refused_by_both(&name, &case, &fresh, &base, last + 1, &program::PROGRAM);
        // The program's own word for it.
        assert!(
            is_the_venues(&why, &program::PROGRAM, 6_063),
            "{name}: {why}"
        );
        let fees = on_chain.protocol_fees.unwrap_or(0) + on_chain.creator_fees.unwrap_or(0);
        holding_fees += u32::from(fees > 0);
        println!(
            "{name}: the largest sale is {last} of the base, the vault holding {fees} of fees"
        );
        edges += 1;
    }
    assert_eq!(
        (edges, uncapped, holding_fees),
        (7, 7, 2),
        "edges found, pools with no edge, edges on a vault that holds fees"
    );
}

/// **A vault is a token account, and a swap that would carry one past the
/// most a balance can be is refused.** The vaults are written near that
/// most, and the trader given what no wallet holds on a chain, where a
/// mint's balances add up to its supply. A sale adds what is sold to the
/// base vault: the last atom that fits is sold and paid to the atom, one
/// more and neither has a price. A buy adds to the quote vault what the
/// trader pays, less the part of its fees the program sends elsewhere:
/// the module counts all of it, so the largest buy it prices is one the
/// program runs, and is short of the largest the program runs by no more
/// than its fees.
///
/// Both vaults here are the Token-2022 program's, which refuses the
/// transfer. The build of the token program the cases run does not: it
/// lets the balance wrap, and on such a vault the module refuses a swap
/// that cannot be sent on a chain and that the program would run here.
#[test]
fn a_swap_that_would_carry_a_vault_past_a_balance_is_refused_by_both() {
    // The token program's own error for it (`Overflow`).
    const OVERFLOW: u32 = 14;
    let (_, case, fresh) = recorded("pumpswap-sol").remove(0);
    let on_chain = state(&fresh, &pool_of(&case));
    let room = 50_000_000_000u64;
    let mut full = fresh.clone();
    set_balance(
        &mut full,
        &on_chain.pool_base_token_account,
        u64::MAX - room,
    );
    let pool = open(&full, &case);
    let base = pool.pair().base.mint;
    let mut bench = full.clone();
    let done = exact_in("pumpswap-sol", &case, &mut bench, &base, room);
    assert_eq!(
        balance(&bench, &on_chain.pool_base_token_account),
        u64::MAX,
        "the base vault, full"
    );
    println!("a sale that fills the base vault pays {}", done.received);
    assert_eq!(
        quote(&full, &*pool, &base, room + 1, Mode::ExactIn, Walk::WIDEST),
        Err(Refusal::NoDepth)
    );
    let why = refused_by_both(
        "pumpswap-sol",
        &case,
        &full,
        &base,
        room + 1,
        &TOKEN_2022_PROGRAM,
    );
    assert!(is_the_venues(&why, &TOKEN_2022_PROGRAM, OVERFLOW), "{why}");

    // A pool quoted in a mint of the Token-2022 program, written to price
    // on its vault alone. Of its protocol fee the buyback wallet is sent a
    // part.
    let name = "pumpswap-token-quote";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    assert_eq!(
        fresh.account(&on_chain.quote_mint).unwrap().owner,
        dad_token::address::TOKEN_2022_PROGRAM
    );
    let room = 1_000_000_000u64;
    let mut full = fresh.clone();
    write(&mut full, &key, 245, &0i128.to_le_bytes());
    set_balance(
        &mut full,
        &on_chain.pool_quote_token_account,
        u64::MAX - room,
    );
    let pool = open(&full, &case);
    let quote_mint = pool.pair().quote.mint;
    let priced = |spend: u64| {
        quote(
            &full,
            &*pool,
            &quote_mint,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .is_ok()
    };
    let runs = |spend: u64| {
        let mut bench = full.clone();
        let req = request(&bench, &*pool, &quote_mint, spend, 1, Mode::ExactIn);
        swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{spend}: {decline}"))
            .outcome
    };
    let largest = |holds: &dyn Fn(u64) -> bool| {
        let (mut yes, mut no) = (room / 2, 2 * room);
        assert!(holds(yes) && !holds(no));
        while no - yes > 1 {
            let middle = yes + (no - yes) / 2;
            if holds(middle) {
                yes = middle;
            } else {
                no = middle;
            }
        }
        yes
    };
    let last_priced = largest(&priced);
    let last_run = largest(&|spend| runs(spend).is_ok());
    let why = runs(last_run + 1).err().unwrap();
    assert!(is_the_venues(&why, &TOKEN_2022_PROGRAM, OVERFLOW), "{why}");
    // The module prices all the room and no more: its largest buy takes
    // the room to the atom, or leaves the atom of it a spend leaves.
    let mut bench = full.clone();
    let done = exact_in(name, &case, &mut bench, &quote_mint, last_priced);
    assert!(room - done.paid <= 1, "{} of {room}", done.paid);
    let fee = charged(&done.ran.outcome.logs).1;
    assert!(
        last_priced <= last_run && last_run - last_priced <= fee,
        "priced to {last_priced}, run to {last_run}, with fees of {fee}"
    );
    println!(
        "the quote vault {room} under full: priced to {last_priced}, run to {last_run}, fees {fee}"
    );
    assert_eq!((last_priced, last_run - last_priced), (room, 246_975));
}

/// **The fee tier is picked on the effective reserve and on the mint's
/// own supply, to the atom.** The reserves are written: with the base
/// vault holding the mint's whole supply the market cap is the effective
/// quote reserve itself, and it is set at a threshold of the fee program's
/// table and one atom under it. The supply of the recorded coin is under
/// the billion it was minted at, and its vault is under its effective
/// reserve by the virtual part: a market cap on either other number lands
/// on the other side of the threshold. Then the table is written out of
/// order, which tells which row the fee program takes where more than one
/// rule would pick the same on mainnet's: the last, in the table's own
/// order, whose threshold the market cap reaches.
#[test]
fn the_fee_tier_is_picked_on_the_effective_reserve_and_the_mints_supply() {
    let mut ran_all = 0;
    for (name, thresholds) in [
        // 420 SOL, where the second row starts, and 1,470 SOL, the third.
        ("pumpswap-sol", [420_000_000_000i128, 1_470_000_000_000]),
        // 59,000 USDC and 300,000 USDC.
        ("pumpswap-usdc", [59_000_000_000, 300_000_000_000]),
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let supply =
            dad_token::mint::supply(&fresh.account(&on_chain.base_mint).unwrap().data).unwrap();
        let virtual_quote = on_chain.virtual_quote_reserves.unwrap();
        assert!(
            supply < 1_000_000_000_000_000 && virtual_quote > 0,
            "{name}"
        );
        for threshold in thresholds {
            let mut fees = Vec::new();
            for effective in [threshold - 1, threshold] {
                let mut bench = fresh.clone();
                set_balance(&mut bench, &on_chain.pool_base_token_account, supply);
                set_balance(
                    &mut bench,
                    &on_chain.pool_quote_token_account,
                    u64::try_from(effective - virtual_quote).unwrap(),
                );
                for input in [on_chain.quote_mint, on_chain.base_mint] {
                    let mut bench = bench.clone();
                    let done = exact_in(name, &case, &mut bench, &input, 1_000_000_000);
                    if input == on_chain.quote_mint {
                        let (_, total) = charged(&done.ran.outcome.logs);
                        fees.push(total);
                    }
                    ran_all += 1;
                }
            }
            // Another row each side of the threshold: the same spend is
            // charged another fee.
            assert_ne!(fees[0], fees[1], "{name}: at {threshold}");
        }
    }
    assert_eq!(ran_all, 16, "swaps at a threshold and an atom under it");

    // A table out of order. The thresholds of its second and third rows
    // are written the other way round, 1,470 SOL before 420 SOL: the row
    // charged is the last one, in the table's own order, whose threshold
    // the market cap reaches. At 500 SOL and at 2,000 SOL that is the
    // third row; the first row under a threshold is not where the fee
    // program stops, and the highest threshold reached is not what it
    // looks for.
    const ROWS_AT: usize = 65 + 4;
    const ROW: usize = 40;
    let name = "pumpswap-sol";
    let (_, case, fresh) = recorded(name).remove(0);
    let on_chain = state(&fresh, &pool_of(&case));
    let supply =
        dad_token::mint::supply(&fresh.account(&on_chain.base_mint).unwrap().data).unwrap();
    let virtual_quote = on_chain.virtual_quote_reserves.unwrap();
    let third = dad_venue_pumpswap::accounts::Fees {
        lp: 20,
        protocol: 5,
        creator: 90,
    };
    for effective in [500_000_000_000i128, 2_000_000_000_000] {
        let mut bench = fresh.clone();
        for (row, threshold) in [(1, 1_470_000_000_000u128), (2, 420_000_000_000)] {
            write(
                &mut bench,
                &program::FEE_CONFIG,
                ROWS_AT + row * ROW,
                &threshold.to_le_bytes(),
            );
        }
        set_balance(&mut bench, &on_chain.pool_base_token_account, supply);
        set_balance(
            &mut bench,
            &on_chain.pool_quote_token_account,
            u64::try_from(effective - virtual_quote).unwrap(),
        );
        let spend = 1_000_000_000;
        let done = exact_in(name, &case, &mut bench, &on_chain.quote_mint, spend);
        let (_, fees) = dad_venue_pumpswap::price::net_of_spend(third, spend).unwrap();
        assert_eq!(
            charged(&done.ran.outcome.logs).1,
            fees,
            "{name}: at {effective}, a table out of order"
        );
    }
}

/// **A pool's own creator rate is charged while the program's config says
/// so**, and the fee program's row where it does not: the switch is
/// written off in the config, and the pool with a rate of its own is
/// charged the row's.
#[test]
fn a_pools_own_creator_rate_stands_while_the_config_says_so() {
    let (_, case, fresh) = recorded("pumpswap-token-quote").remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    assert!(on_chain.creator_fee_bps.unwrap() > 0);
    let global = fresh.account(&program::GLOBAL_CONFIG).unwrap();
    assert!(GlobalConfig::decode(&global.data)
        .unwrap()
        .creator_fee_configurable());
    let mut fees = Vec::new();
    for switched_on in [true, false] {
        let mut bench = fresh.clone();
        if !switched_on {
            write(&mut bench, &program::GLOBAL_CONFIG, 940, &[0]);
        }
        for input in [on_chain.quote_mint, on_chain.base_mint] {
            let mut bench = bench.clone();
            let done = exact_in(
                "pumpswap-token-quote",
                &case,
                &mut bench,
                &input,
                10_000_000,
            );
            fees.push(charged(&done.ran.outcome.logs).1);
        }
    }
    // The pool's own rate is the higher one: 100 basis points against 5.
    assert!(fees[0] > fees[2] && fees[1] > fees[3], "{fees:?}");
}

/// **What the fee program does with a table it cannot charge from.** The
/// row of the quotes that are neither SOL nor USDC, written as zeros, was
/// never set: a pool quoted in a token is charged the row of the pools no
/// migration made. A market cap under every threshold of its table is
/// charged the first row. A table of tiers written empty has no row: the
/// module has no number, and the program refuses the swap.
#[test]
fn a_row_never_set_is_the_flat_row_and_an_empty_table_has_none() {
    // The config's parts, by where mainnet's has them: 25 rows of 40
    // bytes after each count.
    const STABLE_COUNT_AT: usize = 65 + 4 + 25 * 40;
    const OTHER_QUOTE_AT: usize = STABLE_COUNT_AT + 4 + 25 * 40;
    const TIERS_COUNT_AT: usize = 65;
    let (_, case, fresh) = recorded("pumpswap-token-quote").remove(0);
    let quote_mint = open(&fresh, &case).pair().quote.mint;
    let mut unset = fresh.clone();
    write(&mut unset, &program::FEE_CONFIG, OTHER_QUOTE_AT, &[0u8; 24]);
    let mut fees = Vec::new();
    for bench in [&fresh, &unset] {
        let mut bench = bench.clone();
        let done = exact_in(
            "pumpswap-token-quote",
            &case,
            &mut bench,
            &quote_mint,
            10_000_000,
        );
        fees.push(charged(&done.ran.outcome.logs));
    }
    // 25 basis points to the liquidity providers where the row said 20.
    assert!(fees[1].0 > fees[0].0, "{fees:?}");

    // A market cap under the first threshold of its table is charged the
    // first row: the threshold is written above the pool's market cap, and
    // the swap is charged what it was charged before.
    let name = "pumpswap-sol-thin-vault";
    let (_, case, fresh) = recorded(name).remove(0);
    let quote_mint = open(&fresh, &case).pair().quote.mint;
    let mut under = fresh.clone();
    write(
        &mut under,
        &program::FEE_CONFIG,
        TIERS_COUNT_AT + 4,
        &100_000_000_000u128.to_le_bytes(),
    );
    let mut fees = Vec::new();
    for bench in [&fresh, &under] {
        let mut bench = bench.clone();
        let done = exact_in(name, &case, &mut bench, &quote_mint, 10_000_000);
        fees.push(charged(&done.ran.outcome.logs));
    }
    assert_eq!(fees[0], fees[1], "{name}");
    let (effective, supply) = {
        let on_chain = state(&fresh, &pool_of(&case));
        let (base, effective) = reserves(&fresh, &pool_of(&case));
        let supply =
            dad_token::mint::supply(&fresh.account(&on_chain.base_mint).unwrap().data).unwrap();
        (effective * i128::from(supply) / i128::from(base), supply)
    };
    assert!(
        supply > 0 && effective < 100_000_000_000,
        "the market cap, {effective}, is not under the threshold written"
    );

    for (name, count_at) in [
        ("pumpswap-usdc", STABLE_COUNT_AT),
        ("pumpswap-sol", TIERS_COUNT_AT),
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let mut bench = fresh.clone();
        write(&mut bench, &program::FEE_CONFIG, count_at, &[0u8; 4]);
        let pool = open(&bench, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let refusal = quote(
                &bench,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert!(
                matches!(refusal, Err(Refusal::Degenerate(_))),
                "{name}: {refusal:?}"
            );
            let why = refused_by_both(name, &case, &bench, &input, 1_000_000, &program::PROGRAM);
            assert!(
                is_the_venues(&why, &program::PROGRAM, NO_ROW),
                "{name}: {why}"
            );
            println!("{name}: a table with no row: refused by both ({why})");
        }
    }
}

/// **Swaps the program's admin switched off have no quote and no leg, and
/// the program refuses them**: buys by their own bit of the config and
/// sales by theirs, and no other bit of it.
#[test]
fn swaps_switched_off_have_no_quote_and_the_program_refuses_them() {
    let mut refused = 0;
    // Under the second family of instructions, and under the first.
    for name in ["pumpswap-sol", "pumpswap-cashback"] {
        refused += switched_off(name);
    }
    assert_eq!(refused, 12);
}

/// The program's own errors for a swap its config switches off, by their
/// numbers and the names its log gives them (`DisabledBuy`,
/// `DisabledSell`).
const BUYS_OFF: u32 = 6_020;
const SALES_OFF: u32 = 6_021;

/// The swaps of the case `name` with each side switched off in turn: a
/// buy of a pinned spend, a pinned buy and a sale. How many had no quote,
/// no leg, and were refused by the program with its own error for it.
fn switched_off(name: &str) -> u32 {
    let (_, case, fresh) = recorded(name).remove(0);
    let pool = open(&fresh, &case);
    let pair = pool.pair();
    // The pinned buy: a thousandth of the coins a buy of a SOL or a
    // dollar's worth of the quote delivers, at what it costs.
    let delivered = quote(
        &fresh,
        &*pool,
        &pair.quote.mint,
        1_000_000,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap()
    .amount;
    let want = (delivered / 1_000).max(1);
    let cost = quote(
        &fresh,
        &*pool,
        &pair.quote.mint,
        want,
        Mode::ExactOut,
        Walk::WIDEST,
    )
    .unwrap()
    .amount;
    let (mut refused, mut pinned_on) = (0, 0);
    for (flags, buys_off, sales_off) in [
        (0b0_1000u8, true, false),
        (0b1_0000, false, true),
        (0b1_1000, true, true),
        // Creating pools, deposits and withdrawals.
        (0b0_0111, false, false),
    ] {
        let mut off = fresh.clone();
        write(&mut off, &program::GLOBAL_CONFIG, 56, &[flags]);
        for (input, mode, amount, is_off, code) in [
            (
                pair.quote.mint,
                Mode::ExactIn,
                1_000_000,
                buys_off,
                BUYS_OFF,
            ),
            (pair.quote.mint, Mode::ExactOut, want, buys_off, BUYS_OFF),
            (
                pair.base.mint,
                Mode::ExactIn,
                1_000_000,
                sales_off,
                SALES_OFF,
            ),
        ] {
            let what = format!("{name}: flags {flags:#07b}: {input}, {mode:?}");
            let req = match mode {
                Mode::ExactIn => request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn),
                Mode::ExactOut => request(&fresh, &*pool, &input, cost, want, Mode::ExactOut),
            };
            // The leg as it is built while the swaps are on, sent to the
            // chain where they are off.
            let leg = pool
                .leg(&req, &fresh.chain(), &fresh.clock())
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            let mut bench = off.clone();
            let side = pair.side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, req.max_in())
                .unwrap();
            let built = pool.leg(&req, &off.chain(), &off.clock());
            let quoted = quote(&off, &*pool, &input, amount, mode, Walk::WIDEST);
            let creations = creations(&bench, &leg);
            let outcome = bench.run(&leg);
            if is_off {
                assert!(
                    matches!(quoted, Err(Refusal::Inactive(_))),
                    "{what}: {quoted:?}"
                );
                assert!(
                    matches!(built, Err(Decline::Layout(_))),
                    "{what}: {built:?}"
                );
                let why = outcome
                    .err()
                    .unwrap_or_else(|| panic!("{what}: the program ran it"));
                assert!(
                    is_the_venues(&why, &program::PROGRAM, code),
                    "{what}: not the program's error {code}: {why}"
                );
                println!("{what}: no quote, no leg, and refused by the program ({why})");
                refused += 1;
            } else {
                assert!(quoted.is_ok(), "{what}: {quoted:?}");
                assert_eq!(built.as_ref(), Ok(&leg), "{what}");
                let outcome = outcome.unwrap_or_else(|why| panic!("{what}: {why}"));
                // A pinned buy runs at its quote: held to what every swap
                // is held to, and, allowed one atom less, refused.
                if mode == Mode::ExactOut {
                    let ran = Ran {
                        leg: leg.clone(),
                        outcome,
                        creations,
                    };
                    holds(&bench, &case, &*pool, &req, &ran, (cost, want))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    one_atom_short(&off, &*pool, &req, EXCEEDED_SLIPPAGE)
                        .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
                    pinned_on += 1;
                }
            }
        }
    }
    assert_eq!(pinned_on, 2, "{name}: pinned buys run where buys are on");
    refused
}

/// **A pool of an earlier, shorter layout is extended by the swap that
/// finds it short**, to the length the module says, and its account is
/// then held to the rent of that length: what its lamports lack is taken
/// from the trader, and is what the leg declares. The states are written:
/// a recorded pool with lamports taken out of its account.
#[test]
fn a_short_pool_is_extended_at_the_traders_cost() {
    let (mut ran_all, mut charged_rent) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let account = fresh.account(&key).unwrap();
        if account.data.len() >= PoolState::LEN {
            continue;
        }
        let rent_of_the_whole = fresh.svm.minimum_balance_for_rent_exemption(PoolState::LEN);
        let accumulator = fresh
            .svm
            .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
        // As recorded, at the rent of its own length, and a lamport and
        // many lamports short of the rent of its whole length.
        let own = fresh
            .svm
            .minimum_balance_for_rent_exemption(account.data.len());
        for lamports in [
            account.lamports,
            rent_of_the_whole,
            rent_of_the_whole - 1,
            own,
        ] {
            let what = format!(
                "{name}: {} bytes holding {lamports} lamports",
                account.data.len()
            );
            let mut bench = fresh.clone();
            let mut short = account.clone();
            short.lamports = lamports;
            bench.svm.set_account(key, short).unwrap();
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let Some(input) = [pair.quote.mint, pair.base.mint].into_iter().find(|input| {
                quote(
                    &bench,
                    &*pool,
                    input,
                    1_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .is_ok()
            }) else {
                panic!("{what}: no swap of a million atoms either way");
            };
            let done = exact_in(&name, &case, &mut bench, &input, 1_000_000);
            let lacking = rent_of_the_whole.saturating_sub(lamports);
            assert_eq!(
                done.ran.leg.payer_rent,
                accumulator + lacking,
                "{what}: what the leg declares"
            );
            assert_eq!(
                lamports_beyond(
                    &bench,
                    &*pool,
                    &done.req,
                    &done.ran,
                    (1_000_000, done.received)
                ),
                i128::from(done.ran.leg.payer_rent),
                "{what}: what the swap took"
            );
            let after = bench.account(&key).unwrap();
            assert_eq!(after.data.len(), PoolState::LEN, "{what}: its length after");
            assert_eq!(
                after.lamports,
                lamports.max(rent_of_the_whole),
                "{what}: its lamports after"
            );
            ran_all += 1;
            charged_rent += u32::from(lacking > 0);
        }
    }
    assert_eq!(
        (ran_all, charged_rent),
        (16, 8),
        "swaps on a short pool, of which short of its rent"
    );
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program takes, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 10_000_000u64, 3_333_333u64),
            (pair.quote.mint, 1_000_000, 4_000_000),
            (pair.base.mint, 9_000_000, 2_000_000),
            (pair.base.mint, 1_000_000, 5_000_000),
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
            let paid = -ran.outcome.token_delta(&ran.leg.source);
            assert!(
                paid == i128::from(written) || paid == i128::from(written) - 1,
                "{what}: paid {paid}"
            );
            ran_all += 1;
        }
    }
    assert_eq!(
        (ran_all, no_price),
        (46, 10),
        "legs run with another input, without a price"
    );
}

/// **The buyback wallet a pool names is one the program takes, whichever
/// of its list it is.** A pool names one wallet of the list, picked from
/// its own address. The list is written rotated, so that the same pool
/// comes to name each of the eight: a pool opened on that config names
/// the wallet now in its place and the program takes it; and a pool opened
/// before the config moved names the config's wallet all the same, not the
/// one it was opened with.
#[test]
fn every_buyback_wallet_of_the_list_is_one_the_program_takes() {
    // Under the second family of instructions, and under the first.
    for name in ["pumpswap-sol", "pumpswap-cashback"] {
        buyback_list_turned(name);
    }
}

fn buyback_list_turned(name: &str) {
    const LIST_AT: usize = 643;
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let opened_before = open(&fresh, &case);
    let pair = opened_before.pair();
    let global = fresh.account(&program::GLOBAL_CONFIG).unwrap();
    let list: Vec<Address> = GlobalConfig::decode(&global.data)
        .unwrap()
        .buyback_fee_recipients()
        .collect();
    assert_eq!(list.len(), 8);
    let mut met = std::collections::BTreeSet::new();
    for turn in 0..list.len() {
        let mut bench = fresh.clone();
        let mut rotated = list.clone();
        rotated.rotate_left(turn);
        let bytes: Vec<u8> = rotated
            .iter()
            .flat_map(|wallet| wallet.to_bytes())
            .collect();
        write(&mut bench, &program::GLOBAL_CONFIG, LIST_AT, &bytes);
        let wallet = GlobalConfig::decode(&bench.account(&program::GLOBAL_CONFIG).unwrap().data)
            .unwrap()
            .buyback_recipient(&key)
            .unwrap();
        let named =
            dad_token::pda::ata(&wallet, &pair.quote.token_program, &pair.quote.mint).unwrap();
        // Each wallet of the list holds a wrapped-SOL account on chain
        // (all eight, read from the chain); the case recorded the one its
        // pool named, and the bench is given the others, holding nothing:
        // the program pays into them whatever they hold.
        if pair.quote.mint == WRAPPED_SOL_MINT && bench.holds_no_account(&named) {
            bench
                .fund(&wallet, &pair.quote.mint, &pair.quote.token_program, 0)
                .unwrap();
        }
        for (how, pool) in [
            ("opened on it", open(&bench, &case)),
            ("opened before it", opened_before.clone()),
        ] {
            let what = format!("{name}: the list turned by {turn}, a pool {how}");
            let mut bench = bench.clone();
            let amount = 5_000_000;
            let quoted = quote(
                &bench,
                &*pool,
                &pair.quote.mint,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap();
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                amount,
                quoted.amount,
                Mode::ExactIn,
            );
            one_atom_short(&bench, &*pool, &req, TOO_FEW_COINS)
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert!(
                ran.leg
                    .swap
                    .accounts
                    .iter()
                    .any(|meta| meta.pubkey == named && meta.is_writable),
                "{what}: names {wallet}"
            );
            // On a quote of wrapped SOL the leg does not ask for the
            // wallet's account: each wallet of the list holds one on
            // chain, and the bench holds it as the chain does.
            let asks = ran
                .leg
                .token_accounts
                .iter()
                .any(|account| account.address == named && account.owner == wallet);
            assert_eq!(
                asks,
                pair.quote.mint != WRAPPED_SOL_MINT,
                "{what}: asks for its account"
            );
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted.amount),
                "{what}"
            );
        }
        met.insert(wallet);
    }
    assert_eq!(met.len(), 8, "{name}: the turns meet the whole list");
    // A wallet that is not on the list is refused: the list is what the
    // program takes.
    let mut bench = fresh.clone();
    let req = request(
        &bench,
        &*opened_before,
        &pair.quote.mint,
        5_000_000,
        1,
        Mode::ExactIn,
    );
    let mut leg = opened_before
        .leg(&req, &bench.chain(), &bench.clock())
        .unwrap();
    let strangers = bench
        .fund(&STRANGER, &pair.quote.mint, &pair.quote.token_program, 0)
        .unwrap();
    let wallet = GlobalConfig::decode(&global.data)
        .unwrap()
        .buyback_recipient(&key)
        .unwrap();
    let named = dad_token::pda::ata(&wallet, &pair.quote.token_program, &pair.quote.mint).unwrap();
    let places: Vec<usize> = (0..leg.swap.accounts.len())
        .filter(|at| leg.swap.accounts[*at].pubkey == named)
        .collect();
    assert_eq!(places.len(), 1, "{name}");
    leg.swap.accounts[places[0]].pubkey = strangers;
    let trader = bench.trader;
    bench
        .fund(
            &trader,
            &pair.quote.mint,
            &pair.quote.token_program,
            5_000_000,
        )
        .unwrap();
    let why = bench.run(&leg).expect_err("a stranger's account was paid");
    println!("{name}: a stranger's account in the buyback wallet's place: {why}");
    assert!(
        is_the_venues(&why, &program::PROGRAM, NOT_THE_LISTS),
        "{name}: {why}"
    );
}

/// **The first family of instructions, as the program takes it on pools
/// the module trades with the second.** The module builds the first
/// family for the coins that pay cashback only; its lists of accounts are
/// held here on the two other shapes the program has: a pool with a coin
/// creator, which names its second address, and a pool with none, which
/// does not. Both families pay what the module quotes.
///
/// And the one shape the module does not open: a coin that pays cashback
/// on a pool with no coin creator, on a written state.
#[test]
fn the_first_family_takes_the_accounts_the_module_lists_for_it() {
    let (mut ran_all, mut no_creator) = (0, 0);
    let mut over_the_second_familys = Vec::new();
    let everybodys = recorded("pumpswap-cashback")
        .remove(0)
        .2
        .account(&program::GLOBAL_VOLUME_ACCUMULATOR)
        .expect("the case of a coin that pays cashback holds it");
    for (name, has_creator) in [("pumpswap-sol", true), ("pumpswap-flat", false)] {
        let (_, case, fresh) = recorded(name).remove(0);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let key = pool.key();
        let on_chain = state(&fresh, &key);
        assert_eq!(
            on_chain.coin_creator.unwrap() != Address::default(),
            has_creator,
            "{name}"
        );
        let global = fresh.account(&program::GLOBAL_CONFIG).unwrap();
        let global = GlobalConfig::decode(&global.data).unwrap();
        // A buy of the first family names the account the program keeps
        // of everybody's volume. The cases of these pools do not hold it:
        // no leg the module builds for them names it.
        assert!(fresh.account(&program::GLOBAL_VOLUME_ACCUMULATOR).is_none());
        let mut fresh = fresh;
        fresh
            .svm
            .set_account(program::GLOBAL_VOLUME_ACCUMULATOR, everybodys.clone())
            .unwrap();
        for input in [pair.quote.mint, pair.base.mint] {
            let buy = input == pair.quote.mint;
            let amount = 4_000_000;
            let what = format!("{name}: {amount} of {input}, the first family");
            let mut bench = fresh.clone();
            let quoted = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            // The module's leg, for everything but the instruction.
            let mut leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            let second = &leg.swap.accounts;
            let fee_recipient = global.protocol_fee_recipient().unwrap();
            let vault_authority =
                program::creator_vault_authority(&on_chain.coin_creator.unwrap()).unwrap();
            let buyback_wallet = global.buyback_recipient(&key).unwrap();
            let mut ata = |owner: &Address| {
                bench
                    .fund(owner, &pair.quote.mint, &pair.quote.token_program, 0)
                    .unwrap()
            };
            let more = FirstFamily {
                protocol_fee_recipient: fee_recipient,
                protocol_fee_recipient_quote: ata(&fee_recipient),
                creator_vault_authority: vault_authority,
                creator_vault_quote: ata(&vault_authority),
                buyback_wallet,
                accumulator_quote: None,
                pool_v2: has_creator.then(|| program::pool_v2(&pair.base.mint).unwrap()),
            };
            let named = trade::Accounts {
                pool: key,
                trader: bench.trader,
                base_mint: pair.base.mint,
                quote_mint: pair.quote.mint,
                base_token_program: pair.base.token_program,
                quote_token_program: pair.quote.token_program,
                user_base: second[5].pubkey,
                user_quote: second[6].pubkey,
                pool_base: on_chain.pool_base_token_account,
                pool_quote: on_chain.pool_quote_token_account,
                user_volume_accumulator: second[12].pubkey,
                buyback_quote: second[14].pubkey,
            };
            let amounts = if buy {
                Amounts::BuyExactIn {
                    quote: amount,
                    min_base: quoted.amount,
                }
            } else {
                Amounts::Sell {
                    base: amount,
                    min_quote: quoted.amount,
                }
            };
            leg.swap = trade::first_family(&named, &more, amounts);
            let side = pair.side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, amount)
                .unwrap();
            // One atom more than the quote, in the same family: refused.
            let mut short = leg.clone();
            short.swap = trade::first_family(
                &named,
                &more,
                if buy {
                    Amounts::BuyExactIn {
                        quote: amount,
                        min_base: quoted.amount + 1,
                    }
                } else {
                    Amounts::Sell {
                        base: amount,
                        min_quote: quoted.amount + 1,
                    }
                },
            );
            venue_refuses(&bench, &*pool, &req, &short, past_its_limit(&*pool, &req))
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let creations = creations(&bench, &leg);
            let outcome = bench
                .run(&leg)
                .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
            let ran = Ran {
                leg: leg.clone(),
                outcome: outcome.clone(),
                creations,
            };
            // Held to all but the compute. The leg is the module's of the
            // second family with the first family's instruction written
            // into it, which the module does not build for these pools:
            // its number is the second family's, and the first family's
            // instruction burns more than it.
            proof::moves_what_the_leg_says(
                &bench,
                &case,
                &*pool,
                &req,
                &ran,
                (amount, quoted.amount),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
            // Its creations are the leg's, and burn as any creation.
            proof::creations_burn_to_the_unit(&bench, &ran)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            over_the_second_familys.push((
                name,
                buy,
                ran.leg.compute_units,
                ran.leg_units(),
                burns_what_is_declared(&*pool, &req, &ran).is_ok(),
            ));
            assert_eq!(
                outcome.token_delta(&leg.destination),
                i128::from(quoted.amount),
                "{what}: received"
            );
            assert_eq!(
                charged(&outcome.logs).1,
                quoted.fee_amount,
                "{what}: the fee"
            );
            // The other shape's list is refused: the second address is
            // named exactly where the pool has a coin creator.
            let mut other = more;
            other.pool_v2 = (!has_creator).then(|| program::pool_v2(&pair.base.mint).unwrap());
            leg.swap = trade::first_family(&named, &other, amounts);
            let mut again = fresh.clone();
            for owner in [fee_recipient, vault_authority] {
                again
                    .fund(&owner, &pair.quote.mint, &pair.quote.token_program, 0)
                    .unwrap();
            }
            again
                .fund(&trader, &input, &side.token_program, amount)
                .unwrap();
            let why = again
                .run(&leg)
                .err()
                .unwrap_or_else(|| panic!("{what}: the other list ran"));
            assert!(
                is_the_venues(&why, &program::PROGRAM, NOT_THE_LISTS)
                    || is_the_venues(&why, &program::PROGRAM, NOT_THE_POOLS_LIST),
                "{what}: {why}"
            );
            ran_all += 1;
            if has_creator {
                continue;
            }
            // The same pool written as a coin that pays cashback. With no
            // coin creator the program refuses the second family, and of
            // the first family every list but the one of a pool that has
            // neither a creator nor cashback to pay. The module has no
            // such list for a coin that pays cashback: it does not open
            // the pool.
            let mut written = fresh.clone();
            write(&mut written, &key, 244, &[1]);
            assert_eq!(
                MODULE
                    .open(&Candidate::account(key), &written.chain())
                    .err(),
                Some(Refusal::Unsupported(
                    "a coin that pays cashback with no coin creator"
                )),
                "{what}"
            );
            for owner in [fee_recipient, vault_authority] {
                written
                    .fund(&owner, &pair.quote.mint, &pair.quote.token_program, 0)
                    .unwrap();
            }
            let accumulator_quote = written
                .fund(
                    &named.user_volume_accumulator,
                    &pair.quote.mint,
                    &pair.quote.token_program,
                    0,
                )
                .unwrap();
            written
                .fund(&trader, &input, &side.token_program, amount)
                .unwrap();
            let second_family = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap().swap;
            let mut lists = vec![second_family];
            for accumulator_quote in [None, Some(accumulator_quote)] {
                for pool_v2 in [None, Some(program::pool_v2(&pair.base.mint).unwrap())] {
                    let more = FirstFamily {
                        accumulator_quote,
                        pool_v2,
                        ..more
                    };
                    lists.push(trade::first_family(&named, &more, amounts));
                }
            }
            let ran: Vec<bool> = lists
                .into_iter()
                .map(|swap| {
                    leg.swap = swap;
                    written.clone().run(&leg).is_ok()
                })
                .collect();
            assert_eq!(ran, [false, true, false, false, false], "{what}");
            no_creator += 1;
        }
    }
    assert_eq!((ran_all, no_creator), (4, 2));
    // What the module's leg of the second family declares, what the first
    // family's instruction in its place burnt with the creation before
    // it, and whether the transaction was within the limit of that leg.
    println!("the first family in a leg of the second: {over_the_second_familys:?}");
    assert_eq!(
        over_the_second_familys,
        [
            ("pumpswap-sol", true, 78_606, 113_286, false),
            ("pumpswap-sol", false, 75_519, 102_150, false),
            ("pumpswap-flat", true, 72_464, 93_855, false),
            ("pumpswap-flat", false, 69_319, 83_329, true),
        ],
        "the first family in a leg of the second"
    );
}

/// **A vault that cannot move pays nothing.** A vault of the pool written
/// frozen: the module says the pool does not trade, and the program
/// refuses the swap either way.
#[test]
fn a_frozen_vault_is_refused_by_both() {
    let (_, case, fresh) = recorded("pumpswap-sol").remove(0);
    let on_chain = state(&fresh, &pool_of(&case));
    let mut both = 0;
    for vault in [
        on_chain.pool_base_token_account,
        on_chain.pool_quote_token_account,
    ] {
        let mut bench = fresh.clone();
        // A token account's state: 2 is frozen.
        write(&mut bench, &vault, 108, &[2]);
        let pool = open(&bench, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let refusal = quote(
                &bench,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            );
            assert!(
                matches!(refusal, Err(Refusal::Inactive(_))),
                "{vault}: {refusal:?}"
            );
            // The token program of the frozen vault refuses the transfer,
            // with its own error for it (`AccountFrozen`).
            let owner = bench.account(&vault).unwrap().owner;
            let why = refused_by_both("pumpswap-sol", &case, &bench, &input, 1_000_000, &owner);
            assert!(is_the_venues(&why, &owner, 17), "{vault}: {why}");
            println!("{vault} frozen, {input} in: refused by both ({why})");
            both += 1;
        }
    }
    assert_eq!(both, 4);
}

/// **The module registers beside the others**, with the venue the same
/// fee program serves among them, and every account a feed sends for this
/// venue is told for what it is: a pool to this module alone, the fee
/// program's config to both modules that read one.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &dad_venue_pumpfun::MODULE as &'static dyn Venue,
        &MODULE,
        &dad_venue_raydium_clmm::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("pumpswap-sol").remove(0);
    // Whose account, by the venue's program.
    let roles = |key: &Address| -> Vec<(Address, Role)> {
        let account = &case.accounts[key];
        registry
            .roles(&account.owner, &account.data)
            .map(|(venue, role)| (venue.info().program, role))
            .collect()
    };
    let curves = dad_venue_pumpfun::MODULE.info().program;
    assert_eq!(roles(&pool_of(&case)), [(program::PROGRAM, Role::Pool)]);
    assert_eq!(
        roles(&program::GLOBAL_CONFIG),
        [(program::PROGRAM, Role::Config)]
    );
    assert_eq!(
        roles(&program::FEE_CONFIG),
        [(curves, Role::Config), (program::PROGRAM, Role::Config)]
    );
    assert!(std::ptr::eq(
        registry.by_program(&program::PROGRAM).unwrap().info(),
        MODULE.info()
    ));
}

/// **The pool a coin's curve migrates into is found from the coin alone**
/// (`Venue::derive`), on every recorded pool a migration made: the pool of
/// index 0 its coin's authority of the curve program created
/// (`program::canonical_pool`). Quoted in wrapped SOL or USDC, the module
/// derives it from its coin, and from no other mint, and opens it found
/// from the coin from the accounts the case recorded. Quoted in another
/// token, it is at the address of the coin and that token, which the coin
/// alone does not give. A pool no migration made (made by another, or at
/// another index) is derived from neither of its mints: it is found by its
/// account.
#[test]
fn the_pool_a_migration_makes_is_derived_from_the_coin() {
    let (mut derived, mut other, mut not) = (0, 0, 0);
    for (name, case, fresh) in proof::each_recorded(CASES) {
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let (coin, quote_mint) = (on_chain.base_mint, on_chain.quote_mint);
        let made = program::canonical_pool(&coin, &quote_mint) == Some(key);
        assert_eq!(
            made,
            on_chain.index == program::CANONICAL_POOL_INDEX
                && program::pool_authority(&coin) == Some(on_chain.creator),
            "{name}: a pool a migration made is one its coin's authority created at index 0"
        );
        let from: Vec<Address> = [coin, quote_mint]
            .into_iter()
            .filter(|mint| MODULE.derive(mint).iter().any(|c| c.pool == key))
            .collect();
        if !made {
            assert_eq!(from, [], "{name}");
            not += 1;
        } else if [WRAPPED_SOL_MINT, program::USDC_MINT].contains(&quote_mint) {
            assert_eq!(from, [coin], "{name}");
            let found = MODULE
                .derive(&coin)
                .into_iter()
                .find(|c| c.pool == key)
                .unwrap();
            assert_eq!(found.mint, Some(coin), "{name}");
            let pool = MODULE
                .open(&found, &fresh.chain())
                .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            assert_eq!(pool.key(), key, "{name}");
            derived += 1;
        } else {
            assert_eq!(from, [], "{name}");
            other += 1;
        }
    }
    assert_eq!(
        (derived, other, not),
        (7, 2, 5),
        "pools derived from their coin, migrated pools quoted in another token, pools no \
         migration made"
    );
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// and `dad-tx` declare them.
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
    assert_eq!(images, 70, "images held to the chain's");
    // And the other way: a build the module says it was proved against is
    // one a case ran, or one the cases ran before they were recorded again
    // on today's builds, which stays named (docs/upgrade.md): its proofs
    // ran then. A list longer than that says more than was proved.
    let earlier = [
        dad_venue::ProgramBuild::new(
            program::PROGRAM,
            "51a5f6a7fb5a812de7686e593ce6159f6ee59b15771a3d5d37ab661c46d64586",
            458_921_517,
        ),
        dad_venue::ProgramBuild::new(
            program::FEE_PROGRAM,
            "5b6ceda57863f0dcc3e0e3623052f8342c2c81883379699e71d7ed5383cb3dcf",
            456_132_171,
        ),
        dad_venue::ProgramBuild::new(
            program::PROGRAM,
            "1e34f8394915a9ae66d000d10bda7388fc9a6199457517f388d4915ac579670a",
            471_854_493,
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
        let kind = u16::from_le_bytes([data[at], data[at + 1]]);
        if kind == 0 {
            break;
        }
        at += 4 + usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
    }
    data.truncate(at);
    data.extend_from_slice(&kind.to_le_bytes());
    data.extend_from_slice(&(value.len() as u16).to_le_bytes());
    data.extend_from_slice(value);
    // The length of a multisig is no account's.
    assert_ne!(data.len(), 355, "{key}");
    account.lamports = account.lamports.max(10_000_000);
    bench.svm.set_account(*key, account).unwrap();
}

/// **Writes a transfer fee on `mint`**: `older` basis points until
/// `epoch` and `newer` from it on, with no ceiling; and gives every token
/// account of the mint the case holds the extension an account of such a
/// mint has.
fn write_transfer_fee(
    bench: &mut Bench,
    case: &Case,
    mint: &Address,
    epoch: u64,
    (older, newer): (u16, u16),
) {
    let mut value = vec![0u8; 72];
    for (from, bps) in [(0, older), (epoch, newer)] {
        value.extend_from_slice(&from.to_le_bytes());
        value.extend_from_slice(&u64::MAX.to_le_bytes());
        value.extend_from_slice(&bps.to_le_bytes());
    }
    add_extension(bench, mint, 1, &value);
    let accounts: Vec<Address> = case
        .accounts
        .iter()
        .filter(|(_, account)| {
            account.owner == TOKEN_2022_PROGRAM
                && account.data.len() >= 165
                && account.data[..32] == mint.to_bytes()
                && !(account.data.len() > 165 && account.data[165] == 1)
        })
        .map(|(key, _)| *key)
        .collect();
    for key in accounts {
        add_extension(bench, &key, 2, &[0; 8]);
    }
}

/// **A leg sent alone is run with the flags it gives its accounts.** With
/// every token account of the leg there before it, and nothing beside the
/// leg, an account is writable only where the leg's own instructions say
/// so. Under both families of instructions, a buy, a pinned buy and a
/// sale run and pay the quote to the atom.
#[test]
fn a_swap_sent_alone_is_run_with_the_flags_its_leg_gives() {
    let (mut first, mut second) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let cashback = state(&fresh, &pool.key()).is_cashback_coin == Some(true);
        for (input, mode) in [
            (pair.quote.mint, Mode::ExactIn),
            (pair.quote.mint, Mode::ExactOut),
            (pair.base.mint, Mode::ExactIn),
        ] {
            let Some(amount) = LADDER
                .into_iter()
                .find(|amount| quote(&fresh, &*pool, &input, *amount, mode, Walk::WIDEST).is_ok())
            else {
                continue;
            };
            let what = format!("{name}: {amount} of {input}, {mode:?}, alone");
            let quoted = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST).unwrap();
            let (amount_in, amount_out) = match mode {
                Mode::ExactIn => (amount, quoted.amount),
                Mode::ExactOut => (quoted.amount, amount),
            };
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
            one_atom_short(&bench, &*pool, &req, past_its_limit(&*pool, &req))
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            let ran = swap_alone(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert!(ran.creations.is_empty(), "{what}");
            holds(&bench, &case, &*pool, &req, &ran, (amount_in, amount_out))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(amount_out),
                "{what}"
            );
            let paid = -ran.outcome.token_delta(&ran.leg.source);
            let whole = i128::from(amount_in);
            // A buy leaves an atom of its spend with the trader where its
            // net and its fees come to one less.
            assert!(
                paid == whole || (mode == Mode::ExactIn && paid == whole - 1),
                "{what}: the trader paid {paid}"
            );
            if cashback {
                first += 1;
            } else {
                second += 1;
            }
        }
    }
    assert_eq!(
        (first, second),
        (12, 26),
        "swaps sent alone under the first family, and under the second"
    );
}

/// **A sale's minimum is the request's own, zero included; a buy asks
/// one atom at least.** The program takes a sale that asks nothing and
/// pays the quote: the leg of such a request carries zero. It refuses a
/// buy that asks for no coin at all: the leg of such a request carries
/// one atom and is run, and the same leg with its minimum written to zero
/// is refused. Under both families of instructions.
#[test]
fn a_sale_takes_a_minimum_of_zero_and_a_buy_does_not() {
    let (mut sales, mut buys) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            let buy = input == pair.quote.mint;
            let amount = 1_000_000;
            let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            let what = format!("{name}: {amount} of {input}, asked nothing");
            let req = request(&fresh, &*pool, &input, amount, 0, Mode::ExactIn);
            assert_eq!(req.min_out(), 0, "{what}");
            let leg = pool
                .leg(&req, &fresh.chain(), &fresh.clock())
                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
            let side = pair.side(&input).unwrap();
            // The leg sent as built; where it runs, held to what every
            // swap is held to, for the quote.
            let run = |leg: &dad_venue::Leg| {
                let mut bench = fresh.clone();
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
                let creations = creations(&bench, leg);
                let outcome = bench.run(leg)?;
                let received = outcome.token_delta(&leg.destination);
                let ran = Ran {
                    leg: leg.clone(),
                    outcome,
                    creations,
                };
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                Ok::<_, String>(received)
            };
            let minimum = u64::from_le_bytes(leg.swap.data[16..24].try_into().unwrap());
            assert_eq!(minimum, u64::from(buy), "{what}");
            // At the quote, one atom more is refused.
            let at_quote = request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            one_atom_short(&fresh, &*pool, &at_quote, past_its_limit(&*pool, &at_quote))
                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
            assert_eq!(run(&leg), Ok(i128::from(quoted.amount)), "{what}");
            if buy {
                let mut nothing = leg.clone();
                nothing.swap.data[16..24].fill(0);
                let why = run(&nothing).expect_err("the program ran a buy that asks for no coin");
                // The program's own error for a buy of no coin
                // (`ZeroBaseAmount`).
                assert!(
                    is_the_venues(&why, &program::PROGRAM, 6_001),
                    "{what}: {why}"
                );
                buys += 1;
            } else {
                sales += 1;
            }
        }
    }
    assert_eq!(
        (sales, buys),
        (10, 12),
        "sales run with a minimum of zero, and buys refused with one"
    );
}

/// **A mayhem pool is tiered on a billion coins, whatever its mint
/// holds.** The reserves of the two recorded mayhem pools are written:
/// with the base vault holding a billion coins the market cap on a
/// billion coins is the effective quote reserve itself, set at a
/// threshold of the fee program's table and one atom under it. One mint's
/// supply is above a billion coins and the other's below: a market cap on
/// the mint's own supply is on the same side of the threshold both times.
/// The program charges another row each side of it, and the module's
/// quote is the program's, to the atom.
#[test]
fn a_mayhem_pool_is_tiered_on_a_billion_coins() {
    let mut ran_all = 0;
    let mut supplies = Vec::new();
    for name in ["pumpswap-mayhem", "pumpswap-cashback-mayhem-short"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        assert_eq!(on_chain.is_mayhem_mode, Some(true), "{name}");
        assert_eq!(on_chain.quote_mint, WRAPPED_SOL_MINT, "{name}");
        let supply =
            dad_token::mint::supply(&fresh.account(&on_chain.base_mint).unwrap().data).unwrap();
        supplies.push(supply.cmp(&dad_venue_pumpswap::MAYHEM_SUPPLY));
        let virtual_quote = on_chain.virtual_quote_reserves.unwrap_or(0);
        // 420 SOL, where the second row starts, and 1,470 SOL, the third.
        for threshold in [420_000_000_000i128, 1_470_000_000_000] {
            let mut fees = Vec::new();
            for effective in [threshold - 1, threshold] {
                let mut bench = fresh.clone();
                set_balance(
                    &mut bench,
                    &on_chain.pool_base_token_account,
                    dad_venue_pumpswap::MAYHEM_SUPPLY,
                );
                set_balance(
                    &mut bench,
                    &on_chain.pool_quote_token_account,
                    u64::try_from(effective - virtual_quote).unwrap(),
                );
                for input in [on_chain.quote_mint, on_chain.base_mint] {
                    let mut bench = bench.clone();
                    let done = exact_in(name, &case, &mut bench, &input, 1_000_000_000);
                    if input == on_chain.quote_mint {
                        fees.push(charged(&done.ran.outcome.logs).1);
                    }
                    ran_all += 1;
                }
            }
            assert_ne!(fees[0], fees[1], "{name}: at {threshold}");
        }
    }
    assert_eq!(
        supplies,
        [std::cmp::Ordering::Greater, std::cmp::Ordering::Less],
        "the mints' supplies against a billion coins"
    );
    assert_eq!(ran_all, 16, "swaps at a threshold and an atom under it");
}

/// **A transfer fee is the one of the clock's epoch, on any mint of a
/// pool.** The states are written on a migrated pool with both mints
/// under Token-2022.
///
/// A schedule is two fees, the older until an epoch and the newer from
/// it. Written on each mint, at the edges of the clock's epoch: a fee of
/// 1% that starts at the next epoch, or five on, or that ended at this
/// one, withholds nothing now: the module quotes the whole amount and the
/// program pays it, to the atom, each way. The same fee from this epoch,
/// from the last one, or until the next one is in force: no quote either
/// way, and the program delivers less than the pool's quote without it.
///
/// The coin of a migrated pool is looked at as any other mint: with the
/// fee written on it the module has no quote either way, and a buy sent
/// all the same delivers less than the pool's quote without the fee.
#[test]
fn a_transfer_fee_is_the_one_of_the_clocks_epoch_on_either_mint() {
    let name = "pumpswap-token-quote";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    let epoch = fresh.clock().epoch;
    assert!(epoch > 0, "{name}");
    let amount = 5_000_003;
    let plain = |input: &Address| {
        quote(
            &fresh,
            &*open(&fresh, &case),
            input,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap()
    };
    // What the program delivers for the leg, whatever the module quotes.
    let delivered = |bench: &Bench, input: &Address| {
        let pool = open(bench, &case);
        let mut bench = bench.clone();
        let req = request(&bench, &*pool, input, amount, 1, Mode::ExactIn);
        let sent = swap(&mut bench, &*pool, &req).unwrap();
        let outcome = sent
            .outcome
            .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
        outcome.token_delta(&sent.leg.destination)
    };
    let taxed = Err(Refusal::Unsupported("a transfer fee on a mint of the pool"));
    let (mut ran_all, mut withheld) = (0, 0);
    for (what, (older, newer), from, in_force) in [
        ("from five epochs on", (0, 100), epoch + 5, false),
        ("from the next epoch", (0, 100), epoch + 1, false),
        ("from this epoch", (0, 100), epoch, true),
        ("from the last epoch", (0, 100), epoch - 1, true),
        ("until this epoch", (100, 0), epoch, false),
        ("until the next epoch", (100, 0), epoch + 1, true),
        ("always", (100, 100), 0, true),
    ] {
        for mint in [on_chain.quote_mint, on_chain.base_mint] {
            let mut bench = fresh.clone();
            write_transfer_fee(&mut bench, &case, &mint, from, (older, newer));
            let pool = open(&bench, &case);
            for input in [on_chain.quote_mint, on_chain.base_mint] {
                let quoted = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
                if in_force {
                    assert_eq!(quoted, taxed, "{name}: a fee {what} on {mint}: {input}");
                } else {
                    assert_eq!(
                        quoted,
                        Ok(plain(&input)),
                        "{name}: a fee {what} on {mint}: {input}"
                    );
                    let mut bench = bench.clone();
                    exact_in(name, &case, &mut bench, &input, amount);
                    ran_all += 1;
                }
            }
            if in_force {
                // A buy receives the coins, a sale the quote: what the
                // mint withholds on the way to the trader is missing from
                // the quote of the pool without the fee.
                let receives_it = if mint == on_chain.base_mint {
                    on_chain.quote_mint
                } else {
                    on_chain.base_mint
                };
                let got = delivered(&bench, &receives_it);
                let whole = i128::from(plain(&receives_it).amount);
                println!(
                    "{name}: a fee of 1% {what} on {mint}: delivered {got}, the quote without it \
                     {whole}"
                );
                assert!(
                    got < whole && got >= whole * 98 / 100,
                    "{name}: {what}: {mint}"
                );
                withheld += 1;
            }
        }
    }
    assert_eq!(
        (ran_all, withheld),
        (12, 8),
        "swaps on a mint whose fee is not in force, swaps short of the quote by a fee in force"
    );
}

/// **A mint its issuer has paused stops the pool, for the module and for
/// the program.** Either mint of a migrated pool is written as one that
/// can be paused: not paused, the swaps pay the quote to the atom; paused,
/// there is no quote either way and the program refuses the leg.
#[test]
fn a_paused_mint_is_refused_by_both() {
    let name = "pumpswap-token-quote";
    let (_, case, fresh) = recorded(name).remove(0);
    let on_chain = state(&fresh, &pool_of(&case));
    let (mut ran_all, mut refused) = (0, 0);
    for mint in [on_chain.quote_mint, on_chain.base_mint] {
        let pausable = |paused: bool| {
            let mut bench = fresh.clone();
            let mut value = vec![7u8; 32];
            value.push(u8::from(paused));
            add_extension(&mut bench, &mint, 26, &value);
            bench
        };
        let quiet = pausable(false);
        let paused = pausable(true);
        for input in [on_chain.quote_mint, on_chain.base_mint] {
            let what = format!("{name}: {mint} paused: {input}");
            let mut bench = quiet.clone();
            exact_in(name, &case, &mut bench, &input, 5_000_003);
            ran_all += 1;
            // A pool opened while the mint moved, quoted now that it does
            // not.
            let pool = open(&quiet, &case);
            assert_eq!(
                quote(
                    &paused,
                    &*pool,
                    &input,
                    5_000_003,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::Inactive("a mint of the pool is paused")),
                "{what}"
            );
            let mut bench = paused.clone();
            let req = request(&bench, &*pool, &input, 5_000_003, 1, Mode::ExactIn);
            let sent = swap(&mut bench, &*pool, &req).unwrap();
            let why = sent
                .outcome
                .err()
                .unwrap_or_else(|| panic!("{what}: the program ran it"));
            // The Token-2022 program's own error for a paused mint
            // (`MintPaused`).
            assert!(
                is_the_venues(&why, &TOKEN_2022_PROGRAM, 67),
                "{what}: {why}"
            );
            println!("{what}: refused by both ({why})");
            refused += 1;
        }
    }
    assert_eq!((ran_all, refused), (4, 4));
}

/// **The two flags of a pool the module does not read change no swap.**
/// Bytes 269 and 270 of a pool's account say whether its creator rate can
/// be edited and whether it pays rewards to its holders. Written each way
/// on the recorded pool that has one of them set, the swaps pay the same
/// quote, to the atom, and are charged the same fee.
#[test]
fn the_flags_the_module_does_not_read_change_no_swap() {
    let name = "pumpswap-token-quote";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    assert_eq!(fresh.account(&key).unwrap().data[269..271], [0, 1]);
    let mut seen = std::collections::BTreeSet::new();
    let mut ran_all = 0;
    for flags in [[0u8, 0], [1, 0], [0, 1], [1, 1]] {
        let mut bench = fresh.clone();
        write(&mut bench, &key, 269, &flags);
        let pair = open(&bench, &case).pair();
        let mut answers = Vec::new();
        for input in [pair.quote.mint, pair.base.mint] {
            let mut bench = bench.clone();
            let done = exact_in(name, &case, &mut bench, &input, 5_000_003);
            answers.push((done.received, charged(&done.ran.outcome.logs)));
            ran_all += 1;
        }
        seen.insert(answers);
    }
    assert_eq!(seen.len(), 1, "{name}: {seen:?}");
    assert_eq!(ran_all, 8);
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
/// one is. One in 256 is at an address of nine tries.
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
fn account_tries(owner: &Address, side: &dad_venue::Side) -> u32 {
    tries(
        &[
            owner.as_ref(),
            side.token_program.as_ref(),
            side.mint.as_ref(),
        ],
        &dad_token::address::ASSOCIATED_TOKEN_PROGRAM,
    )
}

/// The tries of the account the program keeps of `trader`'s volume, and
/// the account.
fn accumulator_tries(trader: &Address) -> (u32, Address) {
    let (accumulator, bump) = program::user_volume_accumulator_with_bump(trader).unwrap();
    (256 - u32::from(bump), accumulator)
}

/// A wallet with lamports and nothing else at `address`.
fn a_wallet_at(bench: &mut Bench, address: Address, lamports: u64) {
    let wallet = solana_account::Account {
        lamports,
        data: Vec::new(),
        owner: dad_token::address::SYSTEM_PROGRAM,
        executable: false,
        rent_epoch: u64::MAX,
    };
    bench.svm.set_account(address, wallet).unwrap();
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

/// What a swap's leg declared and what its instructions burnt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Burnt {
    /// The leg's number.
    declared: u32,
    /// What its instructions burnt together.
    leg: u64,
    /// What the creation of the accumulator burnt, where the leg carried
    /// it.
    creation: Option<u64>,
    /// The transfers the swap made: the calls its instruction made of
    /// the token programs.
    transfers: usize,
    /// What the leg declares for what an owner can give the wallets'
    /// accounts ([`wallets_declared`]).
    wallets: u32,
}

impl Burnt {
    /// How far under what the leg declared its instructions burnt.
    fn under(&self) -> u64 {
        u64::from(self.declared) - self.leg
    }

    /// **How far under what the leg declares for its swap alone the
    /// swap's instruction burnt**, where the leg carries the creation of
    /// an account of `tries` tries that found nothing at its address:
    /// that creation is declared at 15,289 units and its tries beyond the
    /// first. What it declares for what an owner can give the wallets'
    /// accounts is apart: the accounts here carry none of it.
    fn swap_under(&self, tries: u32) -> i64 {
        let under = i64::try_from(self.under()).unwrap() - i64::from(self.wallets);
        match self.creation {
            Some(creation) => {
                let declared = 15_497 + 1_500 * i64::from(tries - 1);
                under - (declared - i64::try_from(creation).unwrap())
            }
            None => under,
        }
    }
}

/// **A swap of `kind` on the pool at `key`, by the bench's trader, sized
/// by `amount` of what goes in**, with the output pinned at half of what
/// that amount pays where the kind pins it. Built from `held`, sent
/// beside the creation of its token accounts, and held to what every swap
/// is held to. `None` where the pool has no price for it.
fn a_swap_of(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    key: Address,
    kind: Kind,
    amount: u64,
    not_held: Option<Address>,
) -> Option<Burnt> {
    a_swap(what, case, bench, key, kind, amount, not_held, false)
}

/// [`a_swap_of`], and where `there` is set the token accounts of the
/// leg are made before the swap is sent: each creation beside it then
/// finds its account, whatever the mint is written with.
#[allow(clippy::too_many_arguments)]
fn a_swap(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    key: Address,
    kind: Kind,
    amount: u64,
    not_held: Option<Address>,
    there: bool,
) -> Option<Burnt> {
    let pool = MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let pair = pool.pair();
    let input = if kind == Kind::Sell {
        pair.base.mint
    } else {
        pair.quote.mint
    };
    let paid = quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).ok()?;
    let (mode, amount_in, amount_out) = if kind == Kind::Buy {
        let want = (paid.amount / 2).max(1);
        let takes = quote(bench, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST).ok()?;
        (Mode::ExactOut, takes.amount, want)
    } else {
        (Mode::ExactIn, amount, paid.amount)
    };
    let req = request(bench, &*pool, &input, amount_in, amount_out, mode);
    let side = pair.side(&input).unwrap();
    let trader = bench.trader;
    bench
        .fund(&trader, &side.mint, &side.token_program, req.max_in())
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let leg = match not_held {
        Some(account) => pool.leg(&req, &Without(bench.chain(), account), &bench.clock()),
        None => pool.leg(&req, &bench.chain(), &bench.clock()),
    }
    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
    if there {
        bench
            .create_token_accounts(&leg)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
    }
    let creations = creations(bench, &leg);
    let outcome = bench
        .run(&leg)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let ran = Ran {
        leg,
        outcome,
        creations,
    };
    holds(bench, case, &*pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let units = &ran.outcome.units;
    assert!(ran.leg.before.len() <= 1, "{what}");
    Some(Burnt {
        declared: ran.leg.compute_units,
        leg: ran.leg_units(),
        creation: (!ran.leg.before.is_empty()).then(|| units[units.len() - 2]),
        transfers: ran.outcome.token_calls().len(),
        wallets: wallets_declared(bench, &pair, &key, kind),
    })
}

/// **What a leg of `kind` on the pool at `key` declares for the wallets'
/// accounts at their costliest** ([`dad_token::compute::own_units`]), on
/// each transfer from or to a wallet's: a buy moves the base to the
/// recipient and every transfer of the quote from the trader, four under
/// the first family, two under the second and one less for a mayhem
/// coin; a sale moves the base from the trader and the quote once to the
/// recipient; the last transfer from the trader's account clearing its
/// delegate, once ([`dad_token::compute::cleared_units`]). And what the
/// program reads more of the two accounts
/// ([`dad_token::compute::OWN_READ_UNITS`]).
fn wallets_declared(bench: &Bench, pair: &dad_venue::Pair, key: &Address, kind: Kind) -> u32 {
    let on_chain = state(bench, key);
    let first = on_chain.is_cashback_coin == Some(true);
    let mayhem = on_chain.is_mayhem_mode == Some(true);
    let units = |side: &dad_venue::Side, from: bool| {
        let mint = bench.account(&side.mint).unwrap();
        compute::own_units(&mint.data, &side.token_program, from).unwrap()
    };
    let quote_transfers = if first { 4 } else { 2 } - u32::from(mayhem);
    let read = 2 * compute::OWN_READ_UNITS;
    match kind {
        Kind::Sell => {
            units(&pair.base, true)
                + compute::cleared_units(&pair.base.token_program)
                + units(&pair.quote, false)
                + read
        }
        Kind::BuyExactIn | Kind::Buy => {
            units(&pair.base, false)
                + quote_transfers * units(&pair.quote, true)
                + compute::cleared_units(&pair.quote.token_program)
                + read
        }
    }
}

/// The sizes a pool is swapped at where its compute is held: from a
/// thousand atoms to a hundred times the top of the ladder.
const SIZES: [u64; 10] = [
    1_000,
    10_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
    5_000_000_000_000,
];

/// **A leg declares what its swap burns, by the addresses the program
/// derives from the trader.** The program finds the account of a trader's
/// volume, and on a pool of a coin that pays cashback that account's
/// token account of the quote, as the chain derives them, and each
/// address it tries on the way burns 1,500 units. A leg counts them from
/// the bumps of its own derivations.
///
/// On every recorded pool, wallets are found whose two addresses are at
/// 1, 2, 5 and 9 tries and at 1, 2 and 4, and each buys with its spend
/// pinned, buys with its output pinned and sells, twice: a first swap,
/// whose leg carries the creation of the account, and a second that finds
/// it. Every swap is held to what a swap is held to, and its leg to no
/// less than its instructions burnt. And how far under its leg's number
/// each burnt is the same for every wallet, to the unit, on a pool, an
/// instruction and a swap of the two: the tries are all the wallet moves,
/// and the leg counts every one. The creation burns 15,123 units and its
/// tries, the accumulator's own.
#[test]
fn a_leg_declares_what_its_swap_burns_by_the_traders_addresses() {
    // The tries of the accumulator's address and of its token account.
    const WALLETS_AT: [(u32, u32); 7] = [(1, 1), (2, 1), (5, 1), (9, 1), (1, 2), (1, 4), (3, 3)];
    let mut state = 0x7ac1_u64;
    let (mut swaps, mut first_family) = (0, 0);
    // By family and instruction: the least and the most a swap burnt
    // under what its leg declared.
    let mut under: std::collections::BTreeMap<(bool, Kind), (i64, i64)> = Default::default();
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let quote_side = pool.pair().quote;
        let cashback = state_of_cashback(&fresh, &key);
        first_family += u32::from(cashback);
        // By instruction and swap of the two: what each wallet's swap
        // burnt under its leg's number.
        let mut by_swap: std::collections::BTreeMap<(Kind, usize), Vec<u64>> = Default::default();
        for (a, w) in WALLETS_AT {
            let who = found(&mut state, |who| {
                let (tries, accumulator) = accumulator_tries(who);
                tries == a && account_tries(&accumulator, &quote_side) == w
            });
            for kind in KINDS {
                let mut bench = fresh.clone();
                a_wallet_at(&mut bench, who, 100_000_000_000_000);
                (bench.trader, bench.payer) = (who, who);
                for round in 0..2 {
                    let what =
                        format!("{name}: {kind:?}, a wallet at {a} and {w} tries, swap {round}");
                    let Some(burnt) = SIZES.iter().find_map(|size| {
                        a_swap_of(&what, &case, &mut bench, key, kind, *size, None)
                    }) else {
                        break;
                    };
                    // The first swap carries the creation, which burns
                    // 15,123 units and the accumulator's tries; the
                    // second finds the account.
                    assert_eq!(
                        burnt.creation,
                        (round == 0).then_some(15_315 + 1_500 * u64::from(a - 1)),
                        "{what}"
                    );
                    by_swap
                        .entry((kind, round))
                        .or_default()
                        .push(burnt.under());
                    let entry = under
                        .entry((cashback, kind))
                        .or_insert((i64::MAX, i64::MIN));
                    *entry = (
                        entry.0.min(burnt.swap_under(a)),
                        entry.1.max(burnt.swap_under(a)),
                    );
                    swaps += 1;
                }
            }
        }
        for ((kind, round), unders) in &by_swap {
            assert!(
                unders.len() == WALLETS_AT.len() && unders.iter().all(|under| *under == unders[0]),
                "{name}: {kind:?}, swap {round}: under the leg's number by {unders:?}"
            );
        }
        // And every size as a wallet's first swap on the pool as it was
        // recorded, which is where a swap burns the most: a pool of an
        // earlier layout is extended by the first swap it sees.
        let who = a_trader_at_one_try(&mut state, &quote_side);
        for kind in KINDS {
            for size in SIZES {
                let mut bench = fresh.clone();
                a_wallet_at(&mut bench, who, 100_000_000_000_000);
                (bench.trader, bench.payer) = (who, who);
                let what = format!("{name}: {kind:?} of {size}, a first swap");
                let Some(burnt) = a_swap_of(&what, &case, &mut bench, key, kind, size, None) else {
                    continue;
                };
                let entry = under
                    .entry((cashback, kind))
                    .or_insert((i64::MAX, i64::MIN));
                *entry = (
                    entry.0.min(burnt.swap_under(1)),
                    entry.1.max(burnt.swap_under(1)),
                );
                swaps += 1;
            }
        }
    }
    println!("{swaps} swaps; under the swap's own number, by family and instruction: {under:?}");
    assert_eq!(
        (swaps, first_family),
        (876, 4),
        "swaps, and the pools that trade with the first family"
    );
    // By family and instruction: how far under what its leg declares for
    // it a swap's own instruction burnt, at the closest and at the
    // furthest. The program's own number is the most a swap of the kind
    // burnt at the largest numbers a pool holds, and a hundred units: at
    // the sizes of this proof the recorded pools are some hundreds of
    // units under their legs' numbers at the closest. The furthest is a
    // swap that sends one transfer of the quote less than its leg
    // declares, where a fee of the swap comes to no atom: the transfer,
    // and what the program burns to make it.
    assert_eq!(
        under.into_iter().collect::<Vec<_>>(),
        [
            ((false, Kind::BuyExactIn), (513, 6_623)),
            ((false, Kind::Buy), (513, 6_618)),
            ((false, Kind::Sell), (667, 6_961)),
            ((true, Kind::BuyExactIn), (783, 4_076)),
            ((true, Kind::Buy), (783, 4_090)),
            ((true, Kind::Sell), (1_087, 4_304)),
        ]
    );
}

/// Whether the pool at `key` is of a coin that pays cashback: one that
/// trades with the first family of instructions.
fn state_of_cashback(bench: &Bench, key: &Address) -> bool {
    state(bench, key).is_cashback_coin == Some(true)
}

/// A wallet nobody has whose account of the trader's volume and that
/// account's token account of `quote` are both at one try.
fn a_trader_at_one_try(state: &mut u64, quote: &dad_venue::Side) -> Address {
    found(state, |who| {
        let (tries, accumulator) = accumulator_tries(who);
        tries == 1 && account_tries(&accumulator, quote) == 1
    })
}

/// What a swap of each instruction declares and burns for `who` on the
/// pool at `key`, after a first swap that created the account of its
/// volume.
fn each_instruction(
    what: &str,
    case: &Case,
    bench: &Bench,
    key: Address,
    who: Address,
) -> Vec<Burnt> {
    let mut bench = bench.clone();
    a_wallet_at(&mut bench, who, 100_000_000_000_000);
    (bench.trader, bench.payer) = (who, who);
    let size = 1_000_000_000;
    a_swap_of(what, case, &mut bench, key, Kind::BuyExactIn, size, None)
        .unwrap_or_else(|| panic!("{what}: no price"));
    KINDS
        .iter()
        .map(|kind| {
            a_swap_of(what, case, &mut bench, key, *kind, size, None)
                .unwrap_or_else(|| panic!("{what}: {kind:?}: no price"))
        })
        .collect()
}

/// **The pool of `case` moved to another base mint**, on `bench`: the
/// mint's account under `mint`, the pool's at the address its index, its
/// creator and its two mints give, with that address's bump, and its two
/// vaults the new pool's. A pool a migration made keeps being one: its
/// creator is the authority a migration of the new mint signs with. A
/// state the test makes, to move the two addresses a swap derives from
/// the base mint. The pool's new address.
fn moved_to(bench: &mut Bench, case: &Case, mint: Address) -> Address {
    let key = pool_of(case);
    let stored = bench.account(&key).unwrap();
    let pool = PoolState::decode(&stored.data).unwrap();
    let migrated = program::pool_authority(&pool.base_mint) == Some(pool.creator);
    let creator = if migrated {
        program::pool_authority(&mint).unwrap()
    } else {
        pool.creator
    };
    let (at, bump) = dad_token::pda::find(
        &[
            program::seed::POOL,
            &pool.index.to_le_bytes(),
            creator.as_ref(),
            mint.as_ref(),
            pool.quote_mint.as_ref(),
        ],
        &program::PROGRAM,
    )
    .unwrap();
    let base_mint = bench.account(&pool.base_mint).unwrap();
    bench.svm.set_account(mint, base_mint).unwrap();
    let mut moved = stored;
    moved.data[8] = bump;
    moved.data[11..43].copy_from_slice(creator.as_ref());
    moved.data[43..75].copy_from_slice(mint.as_ref());
    bench.svm.set_account(at, moved).unwrap();
    write(bench, &pool.pool_base_token_account, 0, mint.as_ref());
    write(bench, &pool.pool_base_token_account, 32, at.as_ref());
    write(bench, &pool.pool_quote_token_account, 32, at.as_ref());
    at
}

/// **A leg declares what its swap burns, by the addresses the program
/// derives from the pool.** Besides the trader's, a swap of the second
/// family derives two addresses and one of the first family six, and each
/// address tried on the way to one burns 1,500 units: the buyback
/// wallet's token account of the quote and the authority a migration of
/// the base mint signs with; and, for the first family, the pool's second
/// address, the coin creator's vault authority and that authority's token
/// account, and the protocol fee recipient's. The module derived each when
/// it opened the pool, and a leg counts them from those bumps.
///
/// Each is moved alone, on written states of a pool of each family: a
/// coin creator found so that its vault authority, or the authority's
/// token account, is at 1, 3 and 6 tries; a buyback wallet and a protocol
/// fee recipient whose token accounts are; and the pool moved to a base
/// mint whose migration authority, or whose second address, is. On each
/// state a buy of a pinned spend, a buy of a pinned output and a sale are
/// held to what a swap is held to, and each burns under its leg's number
/// by the same units whatever the tries: the leg counted them all. What
/// the leg declares more at six tries than at one is 7,500 where the
/// family derives the address, and nothing where it does not.
#[test]
fn a_leg_declares_what_its_swap_burns_by_the_pools_addresses() {
    let mut state = 0x7ac2_u64;
    let mut swaps = 0;
    // By family: what a leg declares more at six tries than at one, for
    // each address moved.
    let mut counted = Vec::new();
    for (name, first_family) in [("pumpswap-cashback", true), ("pumpswap-sol", false)] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let pair = open(&fresh, &case).pair();
        let quote_side = pair.quote;
        assert_eq!(state_of_cashback(&fresh, &key), first_family, "{name}");
        let who = a_trader_at_one_try(&mut state, &quote_side);
        // The states of one address moved, each with the tries it is at;
        // then what each instruction burnt under its leg's number there.
        let mut held = |moved: &str, states: Vec<(u32, Bench, Address)>| {
            let all: Vec<(u32, Vec<Burnt>)> = states
                .into_iter()
                .map(|(tries, bench, at)| {
                    let what = format!("{name}: {moved} at {tries} tries");
                    (tries, each_instruction(&what, &case, &bench, at, who))
                })
                .collect();
            swaps += 3 * all.len();
            for (tries, burnt) in &all {
                for (at, kind) in KINDS.iter().enumerate() {
                    assert_eq!(
                        burnt[at].under(),
                        all[0].1[at].under(),
                        "{name}: {moved} at {tries} tries, {kind:?}: under the leg's number"
                    );
                }
            }
            let declared_at = |tries: u32| {
                let (_, burnt) = all.iter().find(|(at, _)| *at == tries).unwrap();
                burnt.iter().map(|burnt| burnt.declared).collect::<Vec<_>>()
            };
            let more: Vec<u32> = declared_at(6)
                .iter()
                .zip(declared_at(1))
                .map(|(six, one)| six - one)
                .collect();
            assert!(
                more.iter().all(|units| *units == more[0]),
                "{name}: {moved}"
            );
            counted.push((first_family, moved.to_string(), more[0]));
        };
        // The coin creator: its vault's authority, and that authority's
        // token account of the quote.
        for (moved, of_the_authority) in [
            ("the creator vault's authority", true),
            ("the creator vault's token account", false),
        ] {
            let states = [1u32, 3, 6]
                .into_iter()
                .map(|tries| {
                    let creator = found(&mut state, |creator| {
                        let (authority, bump) =
                            program::creator_vault_authority_with_bump(creator).unwrap();
                        let (authority_tries, account) = (
                            256 - u32::from(bump),
                            account_tries(&authority, &quote_side),
                        );
                        if of_the_authority {
                            (authority_tries, account) == (tries, 1)
                        } else {
                            (authority_tries, account) == (1, tries)
                        }
                    });
                    let mut bench = fresh.clone();
                    write(&mut bench, &key, 211, creator.as_ref());
                    (tries, bench, key)
                })
                .collect();
            held(moved, states);
        }
        // The buyback wallet and the protocol fee recipient: every place
        // of the config's two lists is given the one wallet.
        for (moved, list_at) in [
            ("the buyback wallet's token account", 643usize),
            ("the protocol fee recipient's token account", 57),
        ] {
            let states = [1u32, 3, 6]
                .into_iter()
                .map(|tries| {
                    let wallet = found(&mut state, |wallet| {
                        account_tries(wallet, &quote_side) == tries
                    });
                    let mut bench = fresh.clone();
                    let bytes: Vec<u8> = (0..8).flat_map(|_| wallet.to_bytes()).collect();
                    write(&mut bench, &program::GLOBAL_CONFIG, list_at, &bytes);
                    // A wallet the config lists holds its account of
                    // wrapped SOL, which a leg does not ask for.
                    if quote_side.mint == WRAPPED_SOL_MINT {
                        bench
                            .fund(&wallet, &quote_side.mint, &quote_side.token_program, 0)
                            .unwrap();
                    }
                    (tries, bench, key)
                })
                .collect();
            held(moved, states);
        }
        // The base mint: the authority a migration of it signs with, and
        // the pool's second address. The pool moved keeps the buyback
        // wallet it had, which the module picks from the pool's address.
        let place = |at: &Address| at.as_ref().iter().fold(0u8, |acc, byte| acc ^ byte) % 8;
        for (moved, of_the_authority) in [
            ("the migration authority", true),
            ("the pool's second address", false),
        ] {
            let states = [1u32, 3, 6]
                .into_iter()
                .map(|tries| loop {
                    let mint = found(&mut state, |mint| {
                        let authority = tries_of_authority(mint);
                        let second = 256 - u32::from(program::pool_v2_with_bump(mint).unwrap().1);
                        if of_the_authority {
                            (authority, second) == (tries, 1)
                        } else {
                            (authority, second) == (1, tries)
                        }
                    });
                    let mut bench = fresh.clone();
                    let at = moved_to(&mut bench, &case, mint);
                    if place(&at) == place(&key) {
                        break (tries, bench, at);
                    }
                })
                .collect();
            held(moved, states);
        }
    }
    println!("{swaps} swaps; a leg declares more at six tries than at one: {counted:?}");
    assert_eq!(swaps, 108);
    let counted: Vec<(bool, &str, u32)> = counted
        .iter()
        .map(|(first_family, moved, more)| (*first_family, moved.as_str(), *more))
        .collect();
    assert_eq!(
        counted,
        [
            (true, "the creator vault's authority", 7_500),
            (true, "the creator vault's token account", 7_500),
            (true, "the buyback wallet's token account", 7_500),
            (true, "the protocol fee recipient's token account", 7_500),
            (true, "the migration authority", 7_500),
            (true, "the pool's second address", 7_500),
            (false, "the creator vault's authority", 0),
            (false, "the creator vault's token account", 0),
            (false, "the buyback wallet's token account", 7_500),
            (false, "the protocol fee recipient's token account", 0),
            (false, "the migration authority", 7_500),
            (false, "the pool's second address", 0),
        ],
        "by family: what a leg declares more at six tries of an address than at one"
    );
}

/// The tries of the authority a migration of `mint` signs with.
fn tries_of_authority(mint: &Address) -> u32 {
    256 - u32::from(program::pool_authority_with_bump(mint).unwrap().1)
}

/// **The creation of the account of a trader's volume is declared by
/// what it meets at the account's address, and by the address's tries.**
/// The program's own instruction creates the account ahead of a wallet's
/// first swap; it derives the account's address, and where lamports are
/// there already it tops them up, allocates and assigns in three calls of
/// the system program for one.
///
/// For wallets whose account is at 1, 2, 5 and 9 tries, with the trader
/// paying and with another wallet paying, a first swap is sent where
/// nothing is at the address, where lamports are that are short of the
/// account's rent, and where they cover it. Each is held to what a swap
/// is held to; the creation burns no more than the leg declares for it,
/// and what it burns and what is declared for it, besides the tries, are
/// pinned. Sent again where the account is there, the instruction burns
/// less than any of them. And for a caller that does not hold the
/// account, whose leg carries no creation, the swap creates it itself for
/// less than the leg declares for it.
#[test]
fn the_creation_of_the_volume_account_is_declared_by_what_it_meets() {
    let mut state = 0x7ac3_u64;
    let (_, case, fresh) = recorded("pumpswap-sol").remove(0);
    let key = pool_of(&case);
    let quote_side = open(&fresh, &case).pair().quote;
    let rent = fresh
        .svm
        .minimum_balance_for_rent_exemption(ACCUMULATOR_LEN);
    // By who pays and what is at the address: what the creation burnt
    // and what the leg declared for it, besides the tries.
    let mut seen: std::collections::BTreeMap<(&str, &str), std::collections::BTreeSet<(u64, u64)>> =
        Default::default();
    let mut alone: std::collections::BTreeMap<(&str, &str), std::collections::BTreeSet<u64>> =
        Default::default();
    let mut not_held: Vec<(u32, &str, u64)> = Vec::new();
    let mut there = std::collections::BTreeSet::new();
    for a in [1u32, 2, 5, 9] {
        let who = found(&mut state, |who| {
            let (tries, accumulator) = accumulator_tries(who);
            tries == a && account_tries(&accumulator, &quote_side) == 1
        });
        let (_, accumulator) = accumulator_tries(&who);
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
        for (pays, payer) in [("the trader", who), ("another wallet", wallet(3))] {
            for (meets, lamports) in [
                ("nothing", 0),
                ("lamports short of the rent", 890_880),
                ("lamports that cover the rent", rent),
            ] {
                let what = format!("{a} tries, {pays} paying, {meets} at the address");
                let mut bench = on(payer, lamports);
                let size = 1_000_000_000;
                let first =
                    a_swap_of(&what, &case, &mut bench, key, Kind::BuyExactIn, size, None).unwrap();
                let second =
                    a_swap_of(&what, &case, &mut bench, key, Kind::BuyExactIn, size, None).unwrap();
                // The second swap finds the account: its leg's number is
                // the swap's alone.
                assert_eq!(second.creation, None, "{what}");
                let burnt = first.creation.expect("the first swap carries the creation");
                let declared = u64::from(first.declared - second.declared);
                assert!(burnt <= declared, "{what}: burnt {burnt} of {declared}");
                seen.entry((pays, meets))
                    .or_default()
                    .insert((burnt - its_tries, declared - its_tries));
                // The account is there now: the instruction sent again.
                let again = trade::init_user_volume_accumulator(&payer, &who, &accumulator);
                let outcome = bench.send(std::slice::from_ref(&again)).unwrap();
                there.insert((pays, outcome.units[0] - its_tries));
                // And the instruction alone in its transaction, on the
                // same address: it burns three units more there than
                // before a swap, where another wallet pays.
                let mut bench = on(payer, lamports);
                let outcome = bench.send(std::slice::from_ref(&again)).unwrap();
                assert!(outcome.units[0] <= declared, "{what}: alone");
                alone
                    .entry((pays, meets))
                    .or_default()
                    .insert(outcome.units[0] - its_tries);
            }
        }
        // A caller that does not hold the account: the leg has the trader
        // create it first, as where it is read absent, and declares the
        // most a creation burns.
        for (meets, lamports) in [("nothing", 0), ("lamports short of the rent", 890_880)] {
            let what = format!("{a} tries, the account not held, {meets} at the address");
            let mut bench = on(who, lamports);
            let size = 1_000_000_000;
            let first = a_swap_of(
                &what,
                &case,
                &mut bench,
                key,
                Kind::BuyExactIn,
                size,
                Some(accumulator),
            )
            .unwrap();
            let burnt = first.creation.expect("created first");
            let second =
                a_swap_of(&what, &case, &mut bench, key, Kind::BuyExactIn, size, None).unwrap();
            assert_eq!(second.creation, None, "{what}");
            not_held.push((a, meets, burnt - 1_500 * u64::from(a - 1)));
            assert!(
                first.declared - second.declared == 19_051 + 1_500 * (a - 1),
                "{what}: declared for the creation"
            );
        }
    }
    println!("the creation, burnt and declared besides its tries: {seen:?}");
    println!("alone in its transaction: {alone:?}");
    println!("on an account that is there: {there:?}");
    println!("not held, created first: {not_held:?}");
    // Before a swap: what the creation burnt and what its leg declared
    // for it, besides the tries, the same at 1, 2, 5 and 9 of them.
    let before_a_swap: Vec<_> = seen
        .iter()
        .map(|((pays, meets), each)| {
            let each: Vec<(u64, u64)> = each.iter().copied().collect();
            assert_eq!(each.len(), 1, "{pays}, {meets}: {each:?}");
            (*pays, *meets, each[0].0, each[0].1)
        })
        .collect();
    assert_eq!(
        before_a_swap,
        [
            (
                "another wallet",
                "lamports short of the rent",
                19_048,
                19_051
            ),
            (
                "another wallet",
                "lamports that cover the rent",
                17_070,
                19_051
            ),
            ("another wallet", "nothing", 15_494, 15_497),
            ("the trader", "lamports short of the rent", 18_869, 19_051),
            ("the trader", "lamports that cover the rent", 16_891, 19_051),
            ("the trader", "nothing", 15_315, 15_497),
        ]
    );
    // Alone in its transaction, where another wallet pays, it burns the
    // number the leg declares, to the unit: the highest of each kind.
    let alone: Vec<_> = alone
        .iter()
        .map(|((pays, meets), each)| {
            let each: Vec<u64> = each.iter().copied().collect();
            assert_eq!(each.len(), 1, "{pays}, {meets}: {each:?}");
            (*pays, *meets, each[0])
        })
        .collect();
    assert_eq!(
        alone,
        [
            ("another wallet", "lamports short of the rent", 19_051),
            ("another wallet", "lamports that cover the rent", 17_073),
            ("another wallet", "nothing", 15_497),
            ("the trader", "lamports short of the rent", 18_869),
            ("the trader", "lamports that cover the rent", 16_891),
            ("the trader", "nothing", 15_315),
        ]
    );
    // On an account that is there it creates nothing, and burns less.
    assert_eq!(
        there.into_iter().collect::<Vec<_>>(),
        [("another wallet", 12_551), ("the trader", 12_369)]
    );
    // Not held, created first by the trader: what the trader's creation
    // burns before a swap, whatever the tries, under the 19,051 and its
    // tries the leg declares.
    for (tries, meets, burnt) in not_held {
        let created = if meets == "nothing" { 15_315 } else { 18_869 };
        assert_eq!(burnt, created, "{tries} tries, {meets}");
    }
}

// --- by the mints ----------------------------------------------------------

/// The token accounts of `mint` the case holds.
fn accounts_of(case: &Case, mint: &Address) -> Vec<Address> {
    case.accounts
        .iter()
        .filter(|(_, account)| {
            account.owner == TOKEN_2022_PROGRAM
                && account.data.len() >= 165
                && account.data[..32] == mint.to_bytes()
                && !(account.data.len() > 165 && account.data[165] == 1)
        })
        .map(|(key, _)| *key)
        .collect()
}

/// **Appends an extension to `mint`**, and gives every token account of
/// the mint that the case holds the entry such a mint obliges its
/// accounts to carry: the fee's, the pause's, the hook's.
fn extend(bench: &mut Bench, case: &Case, mint: &Address, kind: u16, value: &[u8]) {
    add_extension(bench, mint, kind, value);
    let obliged: Option<(u16, &[u8])> = match kind {
        1 => Some((2, &[0u8; 8][..])),
        14 => Some((15, &[0u8][..])),
        26 => Some((27, &[][..])),
        _ => None,
    };
    if let Some((on_account, value)) = obliged {
        for key in accounts_of(case, mint) {
            add_extension(bench, &key, on_account, value);
        }
    }
}

/// Writes `entries` on `mint` before the extensions it has.
fn prepend(bench: &mut Bench, mint: &Address, entries: &[(u16, usize)]) {
    let mut account = bench.account(mint).unwrap();
    assert!(account.data.len() > 166, "{mint}: a mint with extensions");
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

/// Writes bytes of nothing after the extensions of `mint`, enough for
/// an entry, to the next length that is a multiple of 250, or to one
/// byte short of it: the runtime charges a program a unit for every 250
/// bytes of an account it hands to the program it calls.
fn pad_to_250s(bench: &mut Bench, mint: &Address, short: bool) {
    let len = bench.account(mint).unwrap().data.len();
    let to = (len + 8).div_ceil(250) * 250 - usize::from(short);
    pad(bench, mint, to - len);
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

/// Extensions a transfer does not look for and that oblige nothing of
/// an account: a close authority, a scaled amount, interest, the two of
/// confidential transfers, a group pointer.
const OTHERS: [(u16, usize); 6] = [(3, 32), (25, 56), (10, 52), (4, 65), (16, 129), (20, 64)];

/// What a mint is written with, by name: each is a state the module
/// quotes, and the program trades as it does the mint without it.
const WRITTEN: [&str; 16] = [
    "one extension more",
    "three more",
    "six more",
    "three more, before its own",
    "a permanent delegate",
    "a pause, off",
    "a hook with no program",
    "a fee that takes nothing",
    "a fee capped at nothing",
    "a fee from five epochs on",
    "what real mints carry, six more",
    "two bytes after its extensions",
    "eight bytes after its extensions",
    "5,000 bytes after its extensions",
    "bytes after its extensions, to a byte short of a multiple of 250",
    "bytes after its extensions, to a multiple of 250",
];

/// Writes `what` of [`WRITTEN`] on `mint`. `false` where the mint
/// already carries what it would add.
fn write_on(bench: &mut Bench, case: &Case, mint: &Address, what: &str) -> bool {
    let epoch = bench.clock().epoch;
    let carries = |bench: &Bench, kind: u16| {
        let data = bench.account(mint).unwrap().data;
        let mut at = 166;
        while at + 4 <= data.len() {
            let this = u16::from_le_bytes([data[at], data[at + 1]]);
            if this == 0 {
                break;
            }
            if this == kind {
                return true;
            }
            at += 4 + usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
        }
        false
    };
    let others = |bench: &mut Bench, n: usize| {
        for (kind, len) in &OTHERS[..n] {
            extend(bench, case, mint, *kind, &vec![0; *len]);
        }
    };
    match what {
        "one extension more" => others(bench, 1),
        "three more" => others(bench, 3),
        "six more" => others(bench, 6),
        "three more, before its own" => prepend(bench, mint, &OTHERS[..3]),
        "a permanent delegate" => extend(bench, case, mint, 12, &[0; 32]),
        "a pause, off" => extend(bench, case, mint, 26, &[0; 33]),
        "a hook with no program" => {
            if carries(bench, 14) {
                return false;
            }
            extend(bench, case, mint, 14, &[0; 64]);
        }
        "a fee that takes nothing" => extend(bench, case, mint, 1, &fee_of((0, 0, 0), (0, 0, 0))),
        "a fee capped at nothing" => {
            extend(bench, case, mint, 1, &fee_of((0, 0, 100), (0, 0, 100)))
        }
        "a fee from five epochs on" => extend(
            bench,
            case,
            mint,
            1,
            &fee_of((0, u64::MAX, 0), (epoch + 5, u64::MAX, 100)),
        ),
        // A close authority, a permanent delegate, confidential
        // transfers, a scaled amount, a pause that is off, and a default
        // state that is not frozen.
        "what real mints carry, six more" => {
            for (kind, value) in [
                (3u16, vec![0u8; 32]),
                (12, vec![0; 32]),
                (4, vec![0; 65]),
                (25, vec![0; 56]),
                (26, vec![0; 33]),
                (6, vec![1]),
            ] {
                extend(bench, case, mint, kind, &value);
            }
        }
        "two bytes after its extensions" => pad(bench, mint, 2),
        "eight bytes after its extensions" => pad(bench, mint, 8),
        "5,000 bytes after its extensions" => pad(bench, mint, 5_000),
        "bytes after its extensions, to a byte short of a multiple of 250" => {
            pad_to_250s(bench, mint, true)
        }
        "bytes after its extensions, to a multiple of 250" => pad_to_250s(bench, mint, false),
        other => panic!("{other}"),
    }
    true
}

/// By family and instruction: the least and the most a swap burnt under
/// what its leg declares for it.
type Under = std::collections::BTreeMap<(bool, Kind), (i64, i64)>;

fn note(under: &mut Under, at: (bool, Kind), burnt: &Burnt, tries: u32) {
    let entry = under.entry(at).or_insert((i64::MAX, i64::MIN));
    *entry = (
        entry.0.min(burnt.swap_under(tries)),
        entry.1.max(burnt.swap_under(tries)),
    );
}

/// **A leg declares what its swap burns, by the mints it moves.** Under
/// Token-2022 a transfer burns by the extensions its mint carries, and
/// the program itself looks through the quote's mint for a transfer fee
/// at every swap: a leg counts both from the two mints, as the pool read
/// them when it was opened.
///
/// On every recorded pool with a mint under Token-2022, and on one of
/// them written as a coin that pays cashback, so that the first family
/// trades a quote under that program too, each such mint is written with
/// more than it carries, alone and both together: extensions a transfer
/// does not look for, after its own and before them; each of the four
/// it looks for, saying nothing that stops a swap; the six that real
/// mints carry; a fee neither schedule of which takes anything, one
/// capped at nothing and in force, and one that starts five epochs on;
/// and bytes after the last extension, two, eight and five thousand,
/// and to a length that is a multiple of 250 and to one byte short of
/// it, either side of a unit the runtime charges the program for the
/// mint it hands over. On each state a wallet buys with
/// its spend pinned, buys with its output pinned and sells, at three
/// sizes, from its first swap on: every swap is held to what a swap is
/// held to, its leg declares no less than it burnt, and each transfer
/// burnt no more than its mint's number.
///
/// And the same wallet makes the same swaps on the pool as it is. What
/// a mint is written with moves no amount, so the two swaps differ by
/// the mints alone: a swap that makes every transfer its leg declares
/// burns over the same swap of the pool as it is what its leg declares
/// over that swap's, to the unit, whatever was written but a fee. A fee
/// is declared at the most its computing burns, and a transfer the swap
/// does not make at its mint's number all the same: those burn that
/// much more or less.
#[test]
fn a_leg_declares_what_its_swap_burns_by_its_mints() {
    const SIZES: [u64; 3] = [1_000_000, 1_000_000_000, 50_000_000_000];
    let mut rng = 0x7ac4_u64;
    let mut under = Under::default();
    let (mut swaps, mut states, mut pools) = (0u32, 0u32, 0u32);
    // The swaps that burnt over the same swap of the pool as it is what
    // their legs declare over that swap's, to the unit.
    let mut to_the_unit = 0u32;
    let everybodys = recorded("pumpswap-cashback")
        .remove(0)
        .2
        .account(&program::GLOBAL_VOLUME_ACCUMULATOR)
        .expect("the case of a coin that pays cashback holds it");
    let mut all = recorded(CASES);
    // One more pool: the one quoted in a token under Token-2022, written
    // as a coin that pays cashback.
    let (name, case, mut written) = recorded("pumpswap-token-quote").remove(0);
    write(&mut written, &pool_of(&case), 244, &[1]);
    written
        .svm
        .set_account(program::GLOBAL_VOLUME_ACCUMULATOR, everybodys)
        .unwrap();
    all.push((format!("{name}, written to pay cashback"), case, written));
    for (name, case, fresh) in all {
        let key = pool_of(&case);
        let pair = open(&fresh, &case).pair();
        let cashback = state_of_cashback(&fresh, &key);
        let heavy: Vec<Address> = [pair.base, pair.quote]
            .iter()
            .filter(|side| side.token_program == TOKEN_2022_PROGRAM)
            .map(|side| side.mint)
            .collect();
        if heavy.is_empty() {
            continue;
        }
        pools += 1;
        let who = a_trader_at_one_try(&mut rng, &pair.quote);
        // Each mint alone, then both where the pool has two.
        let mut sets: Vec<Vec<Address>> = heavy.iter().map(|mint| vec![*mint]).collect();
        if heavy.len() == 2 {
            sets.push(heavy.clone());
        }
        // The swaps of one state, in their order: three sizes, each
        // instruction at each.
        let run = |mut bench: Bench, on: &str| -> Vec<(Kind, Option<Burnt>)> {
            a_wallet_at(&mut bench, who, 100_000_000_000_000);
            (bench.trader, bench.payer) = (who, who);
            let mut ran = Vec::new();
            for size in SIZES {
                for kind in KINDS {
                    let on = format!("{name}: {on}: {kind:?} of {size}");
                    ran.push((
                        kind,
                        a_swap(&on, &case, &mut bench, key, kind, size, None, true),
                    ));
                }
            }
            ran
        };
        // The pool as it is, and the transfers a swap of it makes where
        // it makes them all.
        let as_it_is = run(fresh.clone(), "as it is");
        let mayhem = state(&fresh, &key).is_mayhem_mode == Some(true);
        let every_transfer = 1 + (if cashback { 4 } else { 2 }) - usize::from(mayhem);
        for set in &sets {
            for what in WRITTEN {
                let mut bench = fresh.clone();
                if !set
                    .iter()
                    .all(|mint| write_on(&mut bench, &case, mint, what))
                {
                    continue;
                }
                states += 1;
                let on = format!("{what} on {set:?}");
                let ran = run(bench, &on);
                assert_eq!(ran.len(), as_it_is.len(), "{name}: {on}");
                for ((kind, burnt), (_, plain)) in ran.iter().zip(&as_it_is) {
                    let (Some(burnt), Some(plain)) = (burnt, plain) else {
                        assert_eq!(
                            (burnt.is_some(), plain.is_some()),
                            (false, false),
                            "{name}: {on}: {kind:?}: priced on one and not the other"
                        );
                        continue;
                    };
                    // What a mint is written with moves no amount: the
                    // swap makes the transfers it made.
                    assert_eq!(burnt.transfers, plain.transfers, "{name}: {on}: {kind:?}");
                    let (its, plains) = (burnt.swap_under(1), plain.swap_under(1));
                    if burnt.transfers == every_transfer && !what.starts_with("a fee") {
                        // What the swap burnt more is what its leg
                        // declares more, to the unit.
                        assert_eq!(its, plains, "{name}: {on}: {kind:?}");
                        to_the_unit += 1;
                    } else {
                        // A transfer declared and not made is declared
                        // at more on a heavier mint, and the computing
                        // of a fee at the most it burns.
                        assert!(its >= plains, "{name}: {on}: {kind:?}: {its} and {plains}");
                    }
                    note(&mut under, (cashback, *kind), burnt, 1);
                    swaps += 1;
                }
            }
        }
    }
    println!(
        "{pools} pools, {states} states, {swaps} swaps; under the swap's own number: {under:?}"
    );
    println!("{to_the_unit} of them to the unit of the same swap on the pool as it is");
    assert_eq!((pools, states, swaps), (12, 252, 2_140));
    assert_eq!(to_the_unit, 1_693);
    // By family and instruction, the closest and the furthest a swap's
    // own instruction burnt under what its leg declares for it.
    assert_eq!(
        under.into_iter().collect::<Vec<_>>(),
        [
            ((false, Kind::BuyExactIn), (414, 3_217)),
            ((false, Kind::Buy), (516, 3_361)),
            ((false, Kind::Sell), (666, 4_405)),
            ((true, Kind::BuyExactIn), (414, 3_931)),
            ((true, Kind::Buy), (516, 3_977)),
            ((true, Kind::Sell), (668, 4_482)),
        ]
    );
}

/// **A leg declares what its swap burns at any size, on the states
/// trading leaves a pool in.** What a swap burns moves with its amounts
/// by the program's arithmetic, and with the pool's state by the row of
/// the fee table its market cap picks. On every recorded pool three
/// wallets trade a hundred times each, an instruction and a size drawn
/// at random each time, from a thousand atoms to the largest the pool
/// prices, the pool moving under them: every swap is held to what a swap
/// is held to, and its leg declares no less than it burnt.
#[test]
fn a_leg_declares_what_its_swap_burns_at_any_size() {
    let mut rng = 0x7ac5_u64;
    let draw =
        |rng: &mut u64| u64::from_le_bytes(an_address(rng).to_bytes()[..8].try_into().unwrap());
    let mut under = Under::default();
    let mut swaps = 0u32;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let quote_side = open(&fresh, &case).pair().quote;
        let cashback = state_of_cashback(&fresh, &key);
        for start in 0..3 {
            let who = a_trader_at_one_try(&mut rng, &quote_side);
            let mut bench = fresh.clone();
            a_wallet_at(&mut bench, who, 100_000_000_000_000);
            (bench.trader, bench.payer) = (who, who);
            for step in 0..100 {
                let kind = KINDS[usize::try_from(draw(&mut rng) % 3).unwrap()];
                // Any size of ten to forty-four bits.
                let bits = 10 + draw(&mut rng) % 35;
                let size = (1u64 << bits) | (draw(&mut rng) & ((1u64 << bits) - 1));
                let what = format!("{name}: wallet {start}, swap {step}: {kind:?} of {size}");
                let mut tried = bench.clone();
                let Some(burnt) = a_swap_of(&what, &case, &mut tried, key, kind, size, None) else {
                    continue;
                };
                bench = tried;
                note(&mut under, (cashback, kind), &burnt, 1);
                swaps += 1;
            }
        }
    }
    println!("{swaps} swaps; under the swap's own number: {under:?}");
    assert_eq!(swaps, 4_155);
    assert_eq!(
        under.into_iter().collect::<Vec<_>>(),
        [
            ((false, Kind::BuyExactIn), (414, 6_888)),
            ((false, Kind::Buy), (414, 6_873)),
            ((false, Kind::Sell), (568, 7_074)),
            ((true, Kind::BuyExactIn), (783, 4_149)),
            ((true, Kind::Buy), (869, 4_240)),
            ((true, Kind::Sell), (1_087, 4_336)),
        ]
    );
}

/// A number of `bits` bits, the rest drawn, and no more than a trader
/// is given to pay with.
fn of_bits(rng: &mut u64, bits: u32) -> u64 {
    let draw = u64::from_le_bytes(an_address(rng).to_bytes()[..8].try_into().unwrap());
    let top = 1u64 << (bits - 1);
    (top | (draw & (top - 1))).min(MOST)
}

/// **A bench whose wallet holds its token accounts and the account of its
/// volume**, both of its addresses at one try: they are made by a swap,
/// and the recorded accounts put back as they were, so that a swap on it
/// carries no creation.
fn a_wallet_that_holds_its_accounts(
    name: &str,
    case: &Case,
    fresh: &Bench,
    rng: &mut u64,
) -> Bench {
    let key = pool_of(case);
    let pair = open(fresh, case).pair();
    let who = a_trader_at_one_try(rng, &pair.quote);
    let mut held = fresh.clone();
    a_wallet_at(&mut held, who, 100_000_000_000_000);
    (held.trader, held.payer) = (who, who);
    let what = format!("{name}: the wallet's accounts");
    assert!(
        [Kind::BuyExactIn, Kind::Sell]
            .into_iter()
            .any(|kind| a_swap(&what, case, &mut held, key, kind, 1_000_000, None, true).is_some()),
        "{what}"
    );
    for account in case.accounts.keys() {
        let recorded = fresh.account(account).unwrap();
        held.svm.set_account(*account, recorded).unwrap();
    }
    for side in [&pair.base, &pair.quote] {
        held.fund(&who, &side.mint, &side.token_program, 0)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
    }
    held
}

/// By whether a coin pays cashback and whether it is a mayhem coin: the
/// least and the most a swap burnt under what its leg declares for it.
type UnderByCoin = Vec<((bool, bool), (i64, i64))>;

/// **The swaps of `kind` at the largest numbers a pool holds**: by
/// whether the coin pays cashback, which is the family it trades with,
/// and by whether it is a mayhem coin, the least and the most a swap
/// burnt under its leg's number; and how many ran.
///
/// On every recorded pool, and on the one quoted in a token under
/// Token-2022 written as a coin that pays cashback, a wallet that holds
/// its accounts swaps on states written for it: the base vault, the
/// quote vault, the base mint's supply and the size each at one of
/// three values, from a thousand atoms to the most a balance holds, in
/// every combination; then states drawn by the length of each number in
/// bits, a third at any length, a third among the long ones, and a
/// third with the base vault within four bits of the most a balance
/// holds, which is where the search that set the legs' numbers found
/// the swaps that burn the most. The same on the pool quoted under
/// Token-2022, of either family, with a transfer fee written on each
/// of its mints that takes nothing, and written as a mayhem coin. The
/// quote vault is never written under the fees the pool keeps in it. Every swap the module prices is held
/// to what a swap is held to, and its leg declares no less than it
/// burnt.
fn at_the_largest_numbers(kind: Kind) -> (UnderByCoin, u32) {
    const DRAWS: u32 = 150;
    // By whether the coin pays cashback and whether it is a mayhem coin.
    let mut under = std::collections::BTreeMap::<(bool, bool), (i64, i64)>::new();
    let mut swaps = 0u32;
    let everybodys = recorded("pumpswap-cashback")
        .remove(0)
        .2
        .account(&program::GLOBAL_VOLUME_ACCUMULATOR)
        .expect("the case of a coin that pays cashback holds it");
    let mut all = recorded(CASES);
    let (name, case, mut written) = recorded("pumpswap-token-quote").remove(0);
    write(&mut written, &pool_of(&case), 244, &[1]);
    written
        .svm
        .set_account(program::GLOBAL_VOLUME_ACCUMULATOR, everybodys)
        .unwrap();
    all.push((format!("{name}, written to pay cashback"), case, written));
    // And those two with a transfer fee on each mint that takes nothing:
    // the quote's names a rate and is capped at no atom, which the
    // program computes at every swap.
    let with_fees: Vec<_> = all
        .iter()
        .filter(|(name, _, _)| name.starts_with("pumpswap-token-quote"))
        .map(|(name, case, bench)| {
            let mut bench = bench.clone();
            let pair = open(&bench, case).pair();
            assert!(write_on(
                &mut bench,
                case,
                &pair.quote.mint,
                "a fee capped at nothing"
            ));
            assert!(write_on(
                &mut bench,
                case,
                &pair.base.mint,
                "a fee that takes nothing"
            ));
            (
                format!("{name}, with a fee on each mint that takes nothing"),
                case.clone(),
                bench,
            )
        })
        .collect();
    all.extend(with_fees);
    // And the first two written as a mayhem coin: a swap of one burns
    // less, and the least it burns less is on a quote under Token-2022.
    let as_mayhem: Vec<_> = all
        .iter()
        .filter(|(name, _, _)| {
            name.starts_with("pumpswap-token-quote") && !name.ends_with("takes nothing")
        })
        .map(|(name, case, bench)| {
            let mut bench = bench.clone();
            write(&mut bench, &pool_of(case), 243, &[1]);
            (
                format!("{name}, written as a mayhem coin"),
                case.clone(),
                bench,
            )
        })
        .collect();
    assert_eq!(as_mayhem.len(), 2);
    all.extend(as_mayhem);
    for (name, case, fresh) in all {
        let mut rng = 0x7ac7_u64 ^ ((name.len() as u64) << 16);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let cashback = state_of_cashback(&fresh, &key);
        let mayhem = on_chain.is_mayhem_mode == Some(true);
        let held = a_wallet_that_holds_its_accounts(&name, &case, &fresh, &mut rng);
        let kept = on_chain
            .protocol_fees
            .unwrap_or(0)
            .saturating_add(on_chain.creator_fees.unwrap_or(0));
        let mut one = |base: u64, quote_held: u64, supply: u64, size: u64| {
            let mut bench = held.clone();
            set_balance(&mut bench, &on_chain.pool_base_token_account, base);
            set_balance(
                &mut bench,
                &on_chain.pool_quote_token_account,
                quote_held.max(kept),
            );
            write(&mut bench, &on_chain.base_mint, 36, &supply.to_le_bytes());
            let what = format!("{name}: {kind:?} of {size} on {base}, {quote_held}, {supply}");
            if let Some(burnt) = a_swap(&what, &case, &mut bench, key, kind, size, None, true) {
                let its = burnt.swap_under(1);
                let entry = under
                    .entry((cashback, mayhem))
                    .or_insert((i64::MAX, i64::MIN));
                *entry = (entry.0.min(its), entry.1.max(its));
                swaps += 1;
            }
        };
        const GRID: [u64; 3] = [1 << 10, 1 << 53, MOST];
        for base in GRID {
            for quote_held in GRID {
                for supply in GRID {
                    for size in GRID {
                        one(base, quote_held, supply, size);
                    }
                }
            }
        }
        for draw in 0..DRAWS {
            let ranges: [(u32, u32); 4] = match draw % 3 {
                0 => [(1, 64); 4],
                1 => [(33, 64); 4],
                _ => [(60, 64), (30, 64), (30, 64), (40, 64)],
            };
            let [base, quote_held, supply, size] = ranges.map(|(low, high)| {
                let drawn =
                    u64::from_le_bytes(an_address(&mut rng).to_bytes()[..8].try_into().unwrap());
                let bits = low + u32::try_from(drawn % u64::from(high - low + 1)).unwrap();
                of_bits(&mut rng, bits)
            });
            one(base, quote_held, supply, size);
        }
    }
    println!("{kind:?}: {swaps} swaps; under the swap's own number: {under:?}");
    (under.into_iter().collect(), swaps)
}

/// **A leg declares what its swap burns at the largest numbers a pool
/// holds**, a buy of a pinned spend ([`at_the_largest_numbers`]).
#[test]
fn a_buy_of_a_pinned_spend_burns_what_its_leg_declares_at_the_largest_numbers() {
    let (under, swaps) = at_the_largest_numbers(Kind::BuyExactIn);
    assert_eq!(swaps, 3_319);
    assert_eq!(
        under,
        [
            ((false, false), (215, 8_431)),
            ((false, true), (522, 2_017)),
            ((true, false), (213, 8_993)),
            ((true, true), (223, 1_829)),
        ]
    );
}

/// The same, a buy of a pinned output.
#[test]
fn a_pinned_buy_burns_what_its_leg_declares_at_the_largest_numbers() {
    let (under, swaps) = at_the_largest_numbers(Kind::Buy);
    assert_eq!(swaps, 3_319);
    // The hundred units the numbers carry over the most burnt are at
    // states a climb found
    // ([`a_swap_at_a_state_a_climb_ended_on_burns_what_its_leg_declares`]):
    // the closest here is a hundred more.
    assert_eq!(
        under,
        [
            ((false, false), (201, 9_057)),
            ((false, true), (259, 1_765)),
            ((true, false), (199, 9_621)),
            ((true, true), (291, 1_815)),
        ]
    );
}

/// The same, a sale.
#[test]
fn a_sale_burns_what_its_leg_declares_at_the_largest_numbers() {
    let (under, swaps) = at_the_largest_numbers(Kind::Sell);
    assert_eq!(swaps, 2_701);
    assert_eq!(
        under,
        [
            ((false, false), (341, 9_302)),
            ((false, true), (183, 1_753)),
            ((true, false), (354, 9_835)),
            ((true, true), (329, 2_079)),
        ]
    );
}

/// **The recorded pool of `name`, written as a coin that pays cashback**,
/// which is traded with the first family of instructions, where `first`
/// is set, **and as a mayhem coin** where `mayhem` is.
fn written_as(name: &str, first: bool, mayhem: bool) -> (Case, Bench) {
    let (_, case, mut bench) = recorded(name)
        .into_iter()
        .find(|(n, _, _)| n == name)
        .unwrap_or_else(|| panic!("no case {name}"));
    let key = pool_of(&case);
    if first {
        write(&mut bench, &key, 244, &[1]);
        if bench.account(&program::GLOBAL_VOLUME_ACCUMULATOR).is_none() {
            let everybodys = recorded("pumpswap-cashback")
                .remove(0)
                .2
                .account(&program::GLOBAL_VOLUME_ACCUMULATOR)
                .expect("the case of a coin that pays cashback holds it");
            bench
                .svm
                .set_account(program::GLOBAL_VOLUME_ACCUMULATOR, everybodys)
                .unwrap();
        }
    }
    if mayhem {
        write(&mut bench, &key, 243, &[1]);
    }
    (case, bench)
}

/// A state of a pool a climb ended on: the recorded pool, written as the
/// first family and as a mayhem coin or no more; the instruction; the
/// base vault, the quote vault, the base mint's supply and the size.
type Climbed = (&'static str, bool, bool, Kind, [u64; 4]);

/// **The states a climb ended on**, closest to their leg's number
/// ([`a_swap_at_a_state_a_climb_ended_on_burns_what_its_leg_declares`]):
/// on the pool quoted in a token under Token-2022, the one of each
/// instruction and family whose swap burnt the most, and that of a
/// mayhem coin which sets what such a coin burns less; and the ends of
/// climbs before these numbers, which went past them.
const CLIMBED: [Climbed; 18] = [
    // The states of the climb on the build of 471,854,493 that set each
    // number, and the one of a mayhem coin that sets what such a coin
    // burns less.
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::BuyExactIn,
        [
            405_381_162_829_730_809,
            14_044_101_162_571_375_234,
            8_418_602_752_658_259_260,
            45_119_485_264_618,
        ],
    ),
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::Buy,
        [
            29_197_188_819_821_618,
            13_402_654_986_738_963_044,
            9_972_846_702_341_317_019,
            111_881_445_266_085,
        ],
    ),
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::Sell,
        [
            3_949_656_873_203_952_070,
            10_410_775_477_375_403_627,
            15_031_296_574_730_928_442,
            8_070_450_532_295_881_029,
        ],
    ),
    (
        "pumpswap-token-quote",
        true,
        false,
        Kind::BuyExactIn,
        [
            85_591_646_145_486_097,
            7_245_500_840_013_652_701,
            17_412_479_633_618_286_654,
            17_541_590_807_780,
        ],
    ),
    (
        "pumpswap-token-quote",
        true,
        false,
        Kind::Buy,
        [
            9_181_713_740_301_600_057,
            9_182_698_383_157_998_452,
            18_446_262_542_390_053_426,
            122_816_132_338_509_200,
        ],
    ),
    (
        "pumpswap-token-quote",
        true,
        false,
        Kind::Sell,
        [
            2_359_895_009_496_343_613,
            8_999_559_160_312_352_661,
            11_787_969_546_453_932_975,
            9_223_372_036_864_372_411,
        ],
    ),
    (
        "pumpswap-token-quote",
        false,
        true,
        Kind::Sell,
        [
            40_467_270_187_409,
            12_562_960_915_186_429_248,
            2_838_490_739_121_026_973,
            1_109_171_771_098_659_906,
        ],
    ),
    // The second family's sale, the most of the climb, 93 units past the
    // number the drawing alone had set; and two states 85 and 84 past it.
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::Sell,
        [
            3_949_656_873_203_927_242,
            10_433_244_760_075_402_549,
            12_922_330_592_932_879_993,
            8_070_450_532_247_928_615,
        ],
    ),
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::Sell,
        [
            7_899_313_746_407_850_162,
            14_050_922_424_384_290_815,
            15_987_778_814_604_215_046,
            8_070_450_532_247_928_831,
        ],
    ),
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::Sell,
        [
            7_899_313_746_407_850_162,
            14_050_922_424_384_290_815,
            15_969_764_278_655_778_993,
            8_070_450_532_247_928_831,
        ],
    ),
    // Its buys, each a unit past.
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::BuyExactIn,
        [
            3_170_578_118_133_940_224,
            10_502_296_899_425_402_991,
            8_786_522_872_999_837_695,
            8_796_093_022_207,
        ],
    ),
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::BuyExactIn,
        [
            396_317_875_310_166_016,
            14_532_482_678_825_959_362,
            6_649_215_483_541_360_930,
            5_999_099_488_654,
        ],
    ),
    (
        "pumpswap-token-quote",
        false,
        false,
        Kind::Buy,
        [
            4_503_599_627_370_744,
            9_223_934_986_808_197_119,
            15_762_598_695_796_735_761,
            52_776_558_133_853,
        ],
    ),
    // The first family's: a sale 83 and 82 units past, the buys 6 and 1
    // units under.
    (
        "pumpswap-token-quote",
        true,
        false,
        Kind::Sell,
        [
            2_359_895_009_492_205_447,
            9_223_372_001_286_800_535,
            11_583_267_046_346_973_063,
            9_223_372_036_854_767_616,
        ],
    ),
    (
        "pumpswap-token-quote",
        true,
        false,
        Kind::Sell,
        [
            2_359_895_009_492_205_568,
            9_223_372_001_421_294_178,
            11_583_267_046_346_981_375,
            9_223_372_036_854_775_807,
        ],
    ),
    (
        "pumpswap-token-quote",
        true,
        false,
        Kind::BuyExactIn,
        [
            36_028_797_018_964_870,
            4_611_694_814_520_934_896,
            18_446_744_073_669_550_256,
            424_411_488_323_822,
        ],
    ),
    (
        "pumpswap-token-quote",
        true,
        false,
        Kind::Buy,
        [
            9_181_713_740_301_598_720,
            9_182_699_186_188_187_975,
            18_446_744_073_699_551_615,
            197_952_004_548_216_475,
        ],
    ),
    // A mayhem coin's sale of the second family, at its number before.
    (
        "pumpswap-token-quote",
        false,
        true,
        Kind::Sell,
        [
            4_466_765_987_839,
            16_140_901_064_504_508_415,
            12_571_547_671_153_605_273,
            5_062_045_981_164_471_734,
        ],
    ),
];

/// **The pool `climbed` says, at its state**, with a wallet that holds
/// its accounts (`held`, made once for each pool written): the quote
/// vault never under the fees the pool keeps in it, and the quote mint's
/// supply the most a balance holds, so that the state is one a chain can
/// hold.
fn at_a_climbed_state(
    climbed: &Climbed,
    held: &mut std::collections::BTreeMap<(&'static str, bool, bool), (Case, Bench)>,
    rng: &mut u64,
) -> (Bench, Case, Address) {
    let (name, first, mayhem, _, [base, quote_held, supply, _]) = *climbed;
    let (case, holds) = held.entry((name, first, mayhem)).or_insert_with(|| {
        let (case, fresh) = written_as(name, first, mayhem);
        let bench = a_wallet_that_holds_its_accounts(name, &case, &fresh, rng);
        (case, bench)
    });
    let key = pool_of(case);
    let on_chain = state(holds, &key);
    let mut bench = holds.clone();
    let kept = on_chain
        .protocol_fees
        .unwrap_or(0)
        .saturating_add(on_chain.creator_fees.unwrap_or(0));
    set_balance(&mut bench, &on_chain.pool_base_token_account, base);
    set_balance(
        &mut bench,
        &on_chain.pool_quote_token_account,
        quote_held.max(kept),
    );
    write(&mut bench, &on_chain.base_mint, 36, &supply.to_le_bytes());
    write(
        &mut bench,
        &on_chain.quote_mint,
        36,
        &u64::MAX.to_le_bytes(),
    );
    (bench, case.clone(), key)
}

/// **A leg declares what its swap burns at the states a climb ended on.**
/// A search that draws its states finds few of the swaps that burn the
/// most: they lie where the numbers the program's arithmetic handles are
/// near the most a balance holds, in a region a draw seldom lands in. A
/// climb finds them: from the closest swap so far it changes one or two
/// of the base vault, the quote vault, the base mint's supply and the
/// size at a time, and keeps a state where the swap comes as close or
/// closer, on states a chain can hold only: the base mint's supply at
/// least its vault and what a sale sells, the quote mint's supply the
/// most a balance holds, and a vault and a spend in SOL under 2^59
/// lamports. With the drawing, it set the program's own numbers.
///
/// Each state in [`CLIMBED`] is sent again here, by a wallet that holds
/// its accounts: the swap is held to what a swap is held to, and how far
/// under its leg's number it burnt is pinned. The states that set a
/// number are at the hundred units it carries.
#[test]
fn a_swap_at_a_state_a_climb_ended_on_burns_what_its_leg_declares() {
    let mut rng = 0x7ac8_u64;
    let mut held = std::collections::BTreeMap::new();
    let mut under = Vec::new();
    for climbed in &CLIMBED {
        let (name, first, mayhem, kind, [.., size]) = *climbed;
        let what = format!("{name} (first family {first}, mayhem {mayhem}): {kind:?} of {size}");
        let (mut bench, case, key) = at_a_climbed_state(climbed, &mut held, &mut rng);
        let burnt = a_swap(&what, &case, &mut bench, key, kind, size, None, true)
            .unwrap_or_else(|| panic!("{what}: no price"));
        under.push((first, mayhem, kind, burnt.swap_under(1)));
    }
    println!("under the swap's own number: {under:?}");
    assert_eq!(
        under,
        [
            (false, false, Kind::BuyExactIn, 102),
            (false, false, Kind::Buy, 100),
            (false, false, Kind::Sell, 102),
            (true, false, Kind::BuyExactIn, 101),
            (true, false, Kind::Buy, 102),
            (true, false, Kind::Sell, 101),
            (false, true, Kind::Sell, 223),
            (false, false, Kind::Sell, 101),
            (false, false, Kind::Sell, 303),
            (false, false, Kind::Sell, 303),
            (false, false, Kind::BuyExactIn, 102),
            (false, false, Kind::BuyExactIn, 200),
            (false, false, Kind::Buy, 101),
            (true, false, Kind::Sell, 198),
            (true, false, Kind::Sell, 102),
            (true, false, Kind::BuyExactIn, 100),
            (true, false, Kind::Buy, 102),
            (false, true, Kind::Sell, 128),
        ],
        "by family, mayhem coin and instruction: how far under its leg's number a swap burnt"
    );
}

/// **A leg declares what a wallet's own accounts burn, in every state
/// their owner can leave them in.** With the token program's own
/// instructions, signed by the trader ([`Bench::leave_own`]), an owner
/// can make room in its account for every extension an account can take
/// (`Reallocate`), switch on the guard against a program's call (11) and
/// a memo wanted on what it receives (8), in either order, and off
/// again, approve itself its account's delegate, for all it holds or for
/// exactly what a swap takes, whose last transfer then spends the
/// allowance to nothing and clears the delegate, and make itself its
/// account's close authority. The swap still runs,
/// and each transfer from or to such an account burns more than its
/// mint's number, the program reading the accounts too. A leg reads
/// none of the wallets' accounts, and declares for each transfer from
/// or to them what such an account costs at its costliest
/// ([`dad_token::compute::own_units`]), once for the account it takes
/// from what clearing the delegate costs more
/// ([`dad_token::compute::cleared_units`]), and for each of the two
/// accounts what the program reads more of it
/// ([`dad_token::compute::OWN_READ_UNITS`]).
///
/// At states a climb ended on, closest to their leg's number
/// ([`CLIMBED`]): the first family's buy of a pinned spend and pinned
/// buy, which pay all their fees from the trader's account, four
/// transfers of the quote, and the second family's buy of a pinned
/// spend and sale. The trader's two accounts are each left in either
/// order, as their owner's delegate for nothing, for all or for exactly
/// what the swap takes, with room or not, their owner their close
/// authority or not, 24 states each: each swap is held to its amounts
/// and its limit, and to no more than its leg declares; how far under
/// its number the closest burnt is pinned, and the state it burnt that
/// in is the costliest, the account the swap takes from with the memo
/// first and its delegate allowed exactly what the swap takes, the one
/// it pays into with the guard first, each with the room and its owner
/// its close authority. And one account at a time: what each call of
/// the token program from or to it burnt more than with the account as
/// made, by the state, is pinned, and the close authority is held to
/// costing no call anything.
#[test]
fn a_leg_declares_what_a_wallets_own_extensions_burn() {
    /// What the owner allows itself as its account's delegate.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    enum Allowed {
        Nothing,
        All,
        /// Exactly what the swap takes from the account.
        Taken,
    }
    /// The extension first, the delegate, the room, and the owner its
    /// close authority.
    type State = (u16, Allowed, bool, bool);
    let mut rng = 0x7ac9_u64;
    let mut held = std::collections::BTreeMap::new();
    let mut closest = Vec::new();
    let mut by_call: std::collections::BTreeMap<(bool, State), std::collections::BTreeSet<i64>> =
        std::collections::BTreeMap::new();
    let mut lengths = std::collections::BTreeSet::new();
    let states: Vec<State> = [8u16, 11]
        .into_iter()
        .flat_map(|first| {
            [Allowed::Nothing, Allowed::All, Allowed::Taken]
                .into_iter()
                .flat_map(move |delegate| [false, true].map(move |room| (first, delegate, room)))
        })
        .flat_map(|(first, delegate, room)| {
            [false, true].map(|close| (first, delegate, room, close))
        })
        .collect();
    for climbed in [&CLIMBED[3], &CLIMBED[4], &CLIMBED[0], &CLIMBED[2]] {
        let (name, first, _, kind, [.., size]) = *climbed;
        let what = format!("{name} (first family {first}): {kind:?} of {size}");
        let (bench, case, _) = at_a_climbed_state(climbed, &mut held, &mut rng);
        let pool = open(&bench, &case);
        let pair = pool.pair();
        for side in [&pair.base, &pair.quote] {
            assert_eq!(side.token_program, TOKEN_2022_PROGRAM, "{what}");
        }
        let input = if kind == Kind::Sell {
            pair.base.mint
        } else {
            pair.quote.mint
        };
        let paid = quote(&bench, &*pool, &input, size, Mode::ExactIn, Walk::WIDEST)
            .unwrap_or_else(|why| panic!("{what}: {why:?}"));
        let (mode, amount_in, amount_out) = if kind == Kind::Buy {
            let want = (paid.amount / 2).max(1);
            let takes = quote(&bench, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST)
                .unwrap_or_else(|why| panic!("{what}: {why:?}"));
            (Mode::ExactOut, takes.amount, want)
        } else {
            (Mode::ExactIn, size, paid.amount)
        };
        let req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
        let side = pair.side(&input).unwrap();
        let mut made = bench.clone();
        let trader = made.trader;
        made.fund(&trader, &side.mint, &side.token_program, req.max_in())
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let leg = pool
            .leg(&req, &made.chain(), &made.clock())
            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
        made.create_token_accounts(&leg)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        // The swap on `left`: held to its amounts and its limit, and how
        // far under its number it burnt, with each call of the token
        // program.
        let run = |left: &mut Bench, what: &str| {
            let creations = creations(left, &leg);
            let outcome = left.run(&leg).unwrap_or_else(|why| panic!("{what}: {why}"));
            let ran = Ran {
                leg: leg.clone(),
                outcome,
                creations,
            };
            proof::burns_what_is_declared(&*pool, &req, &ran)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert!(
                -ran.outcome.token_delta(&ran.leg.source) <= i128::from(amount_in)
                    && ran.outcome.token_delta(&ran.leg.destination) >= i128::from(amount_out),
                "{what}: the amounts"
            );
            let under = i64::from(ran.leg.compute_units) - i64::try_from(ran.leg_units()).unwrap();
            let took = u64::try_from(-ran.outcome.token_delta(&ran.leg.source)).unwrap();
            (under, ran.outcome.token_calls(), took)
        };
        let (_, as_made, taken) = run(&mut made.clone(), &what);
        let allowed = |delegate: Allowed| match delegate {
            Allowed::Nothing => None,
            Allowed::All => Some(u64::MAX),
            Allowed::Taken => Some(taken),
        };
        let mut least: Option<(i64, State, State)> = None;
        for source in &states {
            for destination in &states {
                let what = format!("{what}: from {source:?}, to {destination:?}");
                let mut left = made.clone();
                for (account, (first, delegate, room, close)) in
                    [(leg.source, source), (leg.destination, destination)]
                {
                    let len = left
                        .leave_own(&account, *first, allowed(*delegate), *room, *close)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    lengths.insert((*room, len));
                }
                let (under, _, _) = run(&mut left, &what);
                assert!(under >= 0, "{what}: {under} under its number");
                if least.is_none_or(|(least, _, _)| under < least) {
                    least = Some((under, *source, *destination));
                }
            }
        }
        closest.push((first, kind, least.unwrap()));
        // One account at a time, by the calls of the token program.
        for (from, account) in [(true, leg.source), (false, leg.destination)] {
            for state in &states {
                let what = format!("{what}: {state:?}, from {from}");
                let mut left = made.clone();
                left.leave_own(&account, state.0, allowed(state.1), state.2, state.3)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                let (_, calls, _) = run(&mut left, &what);
                assert_eq!(calls.len(), as_made.len(), "{what}: the calls");
                let more = by_call.entry((from, *state)).or_default();
                for (call, plain) in calls.iter().zip(&as_made) {
                    let over = i64::try_from(call.1).unwrap() - i64::try_from(plain.1).unwrap();
                    if over != 0 {
                        more.insert(over);
                    }
                }
            }
        }
    }
    println!("the closest, by family and instruction: {closest:?}");
    // The accounts' lengths: with room for the two extensions alone,
    // each of the two accounts as the mint makes it and five bytes for
    // each; with room for every one, 572.
    assert_eq!(
        lengths.into_iter().collect::<Vec<_>>(),
        [(false, 180), (false, 185), (true, 572)],
        "with room or not, the account's length"
    );
    println!("a call from or to the account, by its state: {by_call:?}");
    // The closest is at the costliest state, on every swap: the account
    // the swap takes from with the memo first, its owner its delegate for
    // exactly what the swap takes, so that the last transfer clears the
    // delegate; the one it pays into with the guard first, its owner its
    // delegate for all; each with the room and its owner its close
    // authority. A hundred units are the program's own number's, and the
    // rest is what the leg declares over the accounts' cost at their
    // costliest: 58 for the two accounts the program reads, of which it
    // burnt 35 and 34 on the first family's two buys, 30 on the second's
    // buy and 28 on its sale.
    let costliest = (
        (8, Allowed::Taken, true, true),
        (11, Allowed::All, true, true),
    );
    assert_eq!(
        closest,
        [
            (true, Kind::BuyExactIn, (123, costliest.0, costliest.1)),
            (true, Kind::Buy, (124, costliest.0, costliest.1)),
            (false, Kind::BuyExactIn, (128, costliest.0, costliest.1)),
            (false, Kind::Sell, (130, costliest.0, costliest.1)),
        ],
        "by family and instruction: how far under its leg's number the closest swap burnt, \
         and the state of the account it takes from and of the one it pays into"
    );
    // The owner its close authority costs no call of the token program
    // anything, in any state; the venue's program reading the account
    // burns more for it, in the closest above.
    for ((from, (first, delegate, room, close)), more) in &by_call {
        if *close {
            assert_eq!(
                Some(more),
                by_call.get(&(*from, (*first, *delegate, *room, false))),
                "from {from}, {first} first, {delegate:?}, room {room}: the close authority"
            );
        }
    }
    let by_call: Vec<_> = by_call
        .into_iter()
        .filter(|((_, state), _)| !state.3)
        .map(|((from, state), more)| {
            (
                (from, (state.0, state.1, state.2)),
                more.into_iter().collect::<Vec<_>>(),
            )
        })
        .collect();
    // A call to the account: the memo first 176, the guard first 230,
    // and the room 39 more; its delegate nothing. From it: the guard
    // first 194, the memo first 248, the delegate 39 more and the room 39
    // more; and where the delegate is allowed exactly what the swap takes,
    // the last call, which clears it, 8 more again. The most, 269 to it
    // and 326 from it, and 8 once, are what a leg declares.
    assert_eq!(
        by_call,
        [
            ((false, (8, Allowed::Nothing, false)), vec![176]),
            ((false, (8, Allowed::Nothing, true)), vec![215]),
            ((false, (8, Allowed::All, false)), vec![176]),
            ((false, (8, Allowed::All, true)), vec![215]),
            ((false, (8, Allowed::Taken, false)), vec![176]),
            ((false, (8, Allowed::Taken, true)), vec![215]),
            ((false, (11, Allowed::Nothing, false)), vec![230]),
            ((false, (11, Allowed::Nothing, true)), vec![269]),
            ((false, (11, Allowed::All, false)), vec![230]),
            (
                (false, (11, Allowed::All, true)),
                vec![i64::from(compute::OWN_TO_UNITS)]
            ),
            ((false, (11, Allowed::Taken, false)), vec![230]),
            ((false, (11, Allowed::Taken, true)), vec![269]),
            ((true, (8, Allowed::Nothing, false)), vec![248]),
            ((true, (8, Allowed::Nothing, true)), vec![287]),
            ((true, (8, Allowed::All, false)), vec![287]),
            ((true, (8, Allowed::All, true)), vec![326]),
            ((true, (8, Allowed::Taken, false)), vec![287, 295]),
            (
                (true, (8, Allowed::Taken, true)),
                vec![
                    i64::from(compute::OWN_FROM_UNITS),
                    i64::from(compute::OWN_FROM_UNITS + compute::OWN_CLEARED_UNITS)
                ]
            ),
            ((true, (11, Allowed::Nothing, false)), vec![194]),
            ((true, (11, Allowed::Nothing, true)), vec![233]),
            ((true, (11, Allowed::All, false)), vec![233]),
            ((true, (11, Allowed::All, true)), vec![272]),
            ((true, (11, Allowed::Taken, false)), vec![233, 241]),
            ((true, (11, Allowed::Taken, true)), vec![272, 280]),
        ],
        "a call from or to the account, by its state: what it burnt more"
    );
}

/// The recorded pools written short at the lengths no recorded pool has.
const WRITTEN_SHORT: [&str; 4] = [
    "pumpswap-cashback",
    "pumpswap-mayhem",
    "pumpswap-sol",
    "pumpswap-token-quote",
];
const WRITTEN_LENGTHS: [usize; 4] = [269, 270, 271, 286];

/// **A swap that extends a pool burns what its leg declares for it.** A
/// pool of an earlier layout is extended by the first swap that finds
/// it short, and where its lamports do not cover the rent of the longer
/// account the swap moves the difference from the trader.
///
/// On every recorded pool of an earlier layout a wallet makes the same
/// swap, with each instruction the pool prices, on three copies of the
/// chain: the pool as recorded, with the rent of its whole length; the
/// pool written whole, the bytes it lacks at zero, which is what the
/// program reads of a pool it has just extended; and the pool a lamport
/// short of that rent. The amounts are the same on the three. What the
/// extension burns is what the first burns over the second, and what
/// moving the rent burns is what the third burns over the first. A leg
/// declares the most of each, where the pool it was opened from is
/// short and short of lamports, and each swap is held to what a swap is
/// held to and burns no more than its leg declares.
///
/// The same on pools written short at lengths no recorded pool has
/// ([`WRITTEN_LENGTHS`]): 269 bytes, which ends where the pool's two
/// flags of its own begin; 270 and 271, with one and both of them; and
/// 286, a byte short of the whole length. Four recorded pools of the
/// whole length, of either family, quoted in SOL and in a token, one a
/// mayhem coin, are each cut to those lengths. A leg declares the
/// extension by the length of the pool it was opened from.
#[test]
fn a_swap_that_extends_a_pool_burns_what_its_leg_declares_for_it() {
    let mut rng = 0x7ac6_u64;
    // By pool and instruction: the bytes the pool had, what the
    // extension burnt, and what moving the rent burnt.
    let mut seen = Vec::new();
    let (mut extension_most, mut rent_most) = (0, 0);
    // And by the length of a pool written short, of the lengths no
    // recorded pool has: the swaps, the least and the most the extension
    // burnt, and the least and the most moving the rent burnt.
    let mut written_seen = std::collections::BTreeMap::<usize, (u32, i64, i64, i64, i64)>::new();
    let mut pools = recorded(CASES);
    for (name, case, fresh) in recorded(CASES) {
        if !WRITTEN_SHORT.contains(&name.as_str()) {
            continue;
        }
        let key = pool_of(&case);
        for len in WRITTEN_LENGTHS {
            let mut bench = fresh.clone();
            let mut pool = bench.account(&key).unwrap();
            assert!(pool.data.len() >= PoolState::LEN, "{name}");
            pool.data.truncate(len);
            bench.svm.set_account(key, pool).unwrap();
            pools.push((
                format!("{name}, written at {len} bytes"),
                case.clone(),
                bench,
            ));
        }
    }
    for (name, case, fresh) in pools {
        let key = pool_of(&case);
        let len = fresh.account(&key).unwrap().data.len();
        if len >= PoolState::LEN {
            continue;
        }
        let quote_side = open(&fresh, &case).pair().quote;
        let who = a_trader_at_one_try(&mut rng, &quote_side);
        // The wallet's accounts and the account of its volume are made
        // by a swap on a copy of the chain whose accounts are put back
        // as they were: the swaps measured carry no creation.
        let mut short = fresh.clone();
        a_wallet_at(&mut short, who, 100_000_000_000_000);
        (short.trader, short.payer) = (who, who);
        let what = format!("{name}: the wallet's accounts");
        assert!(
            [Kind::Sell, Kind::BuyExactIn]
                .into_iter()
                .any(
                    |kind| a_swap(&what, &case, &mut short, key, kind, 1_000_000, None, true)
                        .is_some()
                ),
            "{what}"
        );
        for account in case.accounts.keys() {
            let recorded = fresh.account(account).unwrap();
            short.svm.set_account(*account, recorded).unwrap();
        }
        // The vaults are whole again: what the wallet was paid out of
        // them is taken back, or the mint would be held twice.
        let pair = open(&short, &case).pair();
        for side in [&pair.base, &pair.quote] {
            short
                .fund(&who, &side.mint, &side.token_program, 0)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
        }
        let rent = short.svm.minimum_balance_for_rent_exemption(PoolState::LEN);
        let written = |bench: &Bench, len: usize, lamports: u64| {
            let mut bench = bench.clone();
            let mut pool = bench.account(&key).unwrap();
            pool.data.resize(len, 0);
            pool.lamports = lamports;
            bench.svm.set_account(key, pool).unwrap();
            bench
        };
        let held = short.account(&key).unwrap().lamports.max(rent);
        let recorded = written(&short, len, held);
        let whole = written(&short, PoolState::LEN, held);
        let lacking = written(&short, len, rent - 1);
        for kind in KINDS {
            let what = format!("{name}: {kind:?}");
            // The first of three sizes the pool prices.
            for size in [1_000_000, 1_000_000_000, 1_000_000_000_000] {
                let swap = |bench: &Bench| {
                    let mut bench = bench.clone();
                    let burnt = a_swap(&what, &case, &mut bench, key, kind, size, None, true)?;
                    assert_eq!(burnt.creation, None, "{what}");
                    assert_eq!(
                        bench.account(&key).unwrap().data.len(),
                        PoolState::LEN,
                        "{what}"
                    );
                    Some(burnt)
                };
                let (Some(extends), Some(finds_whole), Some(pays_rent)) =
                    (swap(&recorded), swap(&whole), swap(&lacking))
                else {
                    continue;
                };
                let leg = |swap: &Burnt| i64::try_from(swap.leg).unwrap();
                let extension = leg(&extends) - leg(&finds_whole);
                let rent = leg(&pays_rent) - leg(&extends);
                // What the leg declared for each.
                let declared = (
                    extends.declared - finds_whole.declared,
                    pays_rent.declared - extends.declared,
                );
                assert!(
                    extension <= i64::from(declared.0) && rent <= i64::from(declared.1),
                    "{what}: {extension} and {rent} of {declared:?}"
                );
                if name.contains("written at") {
                    let entry = written_seen.entry(len).or_insert((
                        0,
                        i64::MAX,
                        i64::MIN,
                        i64::MAX,
                        i64::MIN,
                    ));
                    *entry = (
                        entry.0 + 1,
                        entry.1.min(extension),
                        entry.2.max(extension),
                        entry.3.min(rent),
                        entry.4.max(rent),
                    );
                } else {
                    extension_most = extension_most.max(extension);
                    rent_most = rent_most.max(rent);
                    seen.push((name.clone(), kind, len, extension, rent));
                }
                break;
            }
        }
    }
    for line in &seen {
        println!("{line:?}");
    }
    println!("written short, by length: {written_seen:?}");
    // The leg declares the most each burnt on the recorded pools, and
    // no more.
    assert_eq!((extension_most, rent_most), (544, 1_978));
    // Written short: up to 269 bytes the extension burns what it burns
    // from 261, and from 270 more, where the account ends in the pool's
    // two flags of its own or in the fees its vault keeps; the leg
    // declares the most of each.
    assert_eq!(
        written_seen.into_iter().collect::<Vec<_>>(),
        [
            (269, (12, 543, 544, 1_978, 1_978)),
            (270, (12, 597, 597, 1_978, 1_978)),
            (271, (12, 624, 624, 1_978, 1_978)),
            (286, (12, 624, 624, 1_978, 1_978)),
        ],
        "by the length of a pool written short: the swaps, the least and the most extending it \
         burnt, and the least and the most moving its rent burnt"
    );
    let seen: Vec<_> = seen
        .iter()
        .map(|(name, kind, len, extension, rent)| (name.as_str(), *kind, *len, *extension, *rent))
        .collect();
    assert_eq!(
        seen,
        [
            (
                "pumpswap-cashback-mayhem-short",
                Kind::BuyExactIn,
                245,
                530,
                1_977
            ),
            ("pumpswap-cashback-mayhem-short", Kind::Buy, 245, 530, 1_977),
            (
                "pumpswap-cashback-mayhem-short",
                Kind::Sell,
                245,
                530,
                1_977
            ),
            ("pumpswap-cashback-short", Kind::BuyExactIn, 261, 544, 1_978),
            ("pumpswap-cashback-short", Kind::Buy, 261, 544, 1_978),
            ("pumpswap-cashback-short", Kind::Sell, 261, 544, 1_978),
            ("pumpswap-one-atom", Kind::Sell, 211, 416, 1_977),
            ("pumpswap-short", Kind::BuyExactIn, 211, 416, 1_977),
            ("pumpswap-short", Kind::Buy, 211, 416, 1_977),
            ("pumpswap-short", Kind::Sell, 211, 416, 1_977),
        ],
        "by pool and instruction: the bytes the pool had, what extending it burnt, and what \
         moving its rent burnt"
    );
}
