//! **The Heaven module against the Heaven program.**
//!
//! Every recorded pool (a deep one whose coin carries a transfer fee, a
//! thin one with nothing but its virtual SOL, one of each standard
//! config, a Pro pool) is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays
//! reverts, one atom below fails the comparison. The program asks the
//! feed program, which the cases name, for SOL's price on every swap.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, is_an_error_of, is_the_venues, moves_what_the_leg_says, names, one_atom_short, quote,
    recorded, request, swap, swap_alone, trades_by_its_bytes, unaccounted, venue_refuses,
    with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{check, Address, Candidate, LegReq, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_heaven::accounts::{PoolKind, PoolState};
use dad_venue_heaven::program::{self, SOL_USD_FEED, TRADE_EVENT};
use dad_venue_heaven::{HeavenPool, MODULE};

const CASES: &str = "heaven-";
const PRO: &str = "heaven-pro";

/// The program's own error for a swap that pays less than its minimum.
const UNDER_THE_MINIMUM: u32 = 6_013;
/// The program's error for an account another program owns where it
/// wants one of a token program's.
const OWNED_BY_ANOTHER_PROGRAM: u32 = 3_007;
/// The program's error for an account that is not initialized.
const NOT_INITIALIZED: u32 = 3_012;

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pool is asked for, each way: of SOL on a buy, of the coin
/// on a sale, as many atoms of each.
const BUYS: [u64; 6] = [
    1_000,
    1_000_000,
    10_009_999,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
];
const SALES: [u64; 6] = [
    1_000_000,
    1_000_000_000,
    1_000_000_000_007,
    100_000_000_000_000,
    10_000_000_000_000_000,
    100_000_000_000_000_000,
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

/// Writes `bytes` into an account of the bench at `at`.
fn write(bench: &mut Bench, key: &Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
}

/// A tier of a group of fees, as the program keeps it: a cap of market
/// cap and the rates of a buy and of a sale.
fn tier(cap: u64, buy_bps: u32, sell_bps: u32) -> [u8; 16] {
    let mut t = [0u8; 16];
    t[..8].copy_from_slice(&cap.to_le_bytes());
    t[8..12].copy_from_slice(&buy_bps.to_le_bytes());
    t[12..].copy_from_slice(&sell_bps.to_le_bytes());
    t
}

/// Where the fees of a pool are read from: its config's at 88 for a
/// standard pool, its own at 96 for a Pro pool.
fn fees_at(bench: &Bench, case: &Case) -> (Address, usize) {
    let key = pool_of(case);
    let pool = state(bench, &key);
    match PoolKind::of(pool.kind).unwrap() {
        PoolKind::Standard => (pool.config, 88),
        PoolKind::Pro => (key, 96),
    }
}

/// **What the program says of a swap**, from the event it logs: the
/// reserves after it, its fee, and what it took and paid of each side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Event {
    base_reserve: u64,
    quote_reserve: u64,
    fee: u64,
    base_in: u64,
    base_out: u64,
    quote_in: u64,
    quote_out: u64,
}

fn event(logs: &[String]) -> Event {
    let mut events = logs
        .iter()
        .filter_map(|line| line.strip_prefix("Program data: "))
        .filter_map(dad_conformance::rpc::unbase64)
        .filter(|data| data.len() >= 80 && data[..8] == TRADE_EVENT);
    let data = events.next().expect("no event of a swap in the logs");
    assert!(events.next().is_none(), "two swaps in one transaction");
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    Event {
        base_reserve: word(8),
        quote_reserve: word(16),
        fee: word(32),
        base_in: word(48),
        base_out: word(56),
        quote_in: word(64),
        quote_out: word(72),
    }
}

/// What a swap did, held to its quote and to what every swap is held to.
struct Done {
    units: u64,
    declared: u32,
}

/// **A swap at zero slippage, held to the module's quote**: the
/// destination receives the quote to the atom and the source loses the
/// amount; the same swap asked for an atom more is refused by the
/// program for its minimum; the fee the quote states is the one the
/// program logs and the one the pool's reserves leave; the reserves the
/// program leaves are the curve's; and everything a swap is held to
/// holds.
fn held(name: &str, case: &Case, bench: &mut Bench, input: &Address, amount: u64) -> Done {
    let pool = open(bench, case);
    held_on(name, case, bench, &*pool, input, amount, &bench.clone())
}

/// [`held`] for a request the caller writes from the quote's (another
/// wallet, another payer), sent on `bench`.
fn held_on(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    quoted_on: &Bench,
) -> Done {
    let what = format!("{name}: {amount} of {input}");
    let quoted = quote(quoted_on, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let req = LegReq {
        trader: bench.trader,
        recipient: bench.trader,
        payer: bench.payer,
        ..request(bench, pool, input, amount, quoted.amount, Mode::ExactIn)
    };
    sent_held(
        &what,
        case,
        bench,
        pool,
        &req,
        (quoted.fee_amount, quoted.fee_mint),
    )
}

/// A request sent and held: [`held`]'s points, for `req` as it is.
fn sent_held(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    pool: &dyn Pool,
    req: &LegReq,
    fee: (u64, Address),
) -> Done {
    let key = pool.key();
    let buy = req.input == pool.pair().quote.mint;
    one_atom_short(bench, pool, req, UNDER_THE_MINIMUM)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let before = state(bench, &key);
    let ran = swap(bench, pool, req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", req.amount_out));
    check_ran(what, bench, case, pool, req, &ran, &before, buy, fee)
}

/// [`held`], the whole transaction's compute aside: the leg's own
/// instruction is held to what it declares, and every other point of a
/// swap holds. Beside each swap the bench looks for, or creates, both its
/// token accounts, and for a coin of many extensions looking for one that
/// is there costs more than `dad-tx` allows a transaction over its legs.
fn held_leg(name: &str, case: &Case, bench: &mut Bench, input: &Address, amount: u64) -> Done {
    let what = format!("{name}: {amount} of {input}");
    let pool = open(bench, case);
    let quoted = quote(bench, &*pool, input, amount, Mode::ExactIn, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let req = request(bench, &*pool, input, amount, quoted.amount, Mode::ExactIn);
    one_atom_short(bench, &*pool, &req, UNDER_THE_MINIMUM)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let before = state(bench, &pool.key());
    let ran = swap(bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", req.amount_out));
    let buy = *input == pool.pair().quote.mint;
    let fee = (quoted.fee_amount, quoted.fee_mint);
    check_ran_as(
        &what, bench, case, &*pool, &req, &ran, &before, buy, fee, false,
    )
}

#[allow(clippy::too_many_arguments)]
fn check_ran(
    what: &str,
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    req: &LegReq,
    ran: &Ran,
    before: &PoolState,
    buy: bool,
    fee: (u64, Address),
) -> Done {
    check_ran_as(what, bench, case, pool, req, ran, before, buy, fee, true)
}

/// [`check_ran`], with the whole transaction held to its compute, or the
/// leg's own instruction alone (`whole` false).
#[allow(clippy::too_many_arguments)]
fn check_ran_as(
    what: &str,
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    req: &LegReq,
    ran: &Ran,
    before: &PoolState,
    buy: bool,
    (fee, fee_mint): (u64, Address),
    whole: bool,
) -> Done {
    let key = pool.key();
    let amounts = (req.amount_in, req.amount_out);
    if whole {
        holds(bench, case, pool, req, ran, amounts)
    } else {
        moves_what_the_leg_says(bench, case, pool, req, ran, amounts)
    }
    .unwrap_or_else(|why| panic!("{what}: {why}"));
    let received = ran.outcome.token_delta(&ran.leg.destination);
    let paid = -ran.outcome.token_delta(&ran.leg.source);
    assert_eq!(
        (paid, received),
        (i128::from(req.amount_in), i128::from(req.amount_out)),
        "{what}: paid and received"
    );
    // The fee: the program's own word for it, and what the pool's
    // reserves leave of the swap's amounts. A fee in SOL is the one the
    // program's event states; a fee in the coin the event states as
    // nothing, and it stays in the coin's vault, out of the reserve.
    let coin = pool.pair().base.mint;
    assert!(fee_mint == WRAPPED_SOL_MINT || fee_mint == coin, "{what}");
    let (sol_fee, coin_fee) = if fee_mint == coin { (0, fee) } else { (fee, 0) };
    let logged = event(&ran.outcome.logs);
    let after = state(bench, &key);
    assert_eq!(logged.fee, sol_fee, "{what}: the fee the program logs");
    assert_eq!(
        (logged.base_reserve, logged.quote_reserve),
        (after.base_reserve, after.quote_reserve),
        "{what}: the reserves the program logs"
    );
    // What left the coin's vault or reached it, and what a transfer of it
    // withheld on the way, which the trader bears on a Pro pool.
    let vault = ran.outcome.token_delta(&before.base_vault);
    if buy {
        let sent = u64::try_from(-vault).unwrap();
        assert_eq!(
            sent - withheld(bench, before, sent),
            req.amount_out,
            "{what}: what the vault sent, less what its transfer withheld"
        );
        assert_eq!(
            after.quote_reserve - before.quote_reserve,
            req.amount_in - sol_fee,
            "{what}: SOL into the curve"
        );
        assert_eq!(
            before.base_reserve - after.base_reserve,
            sent + coin_fee,
            "{what}: the coin out of the curve"
        );
        assert_eq!(
            (logged.quote_in, logged.base_out),
            (req.amount_in, req.amount_out)
        );
    } else {
        let arrived = u64::try_from(vault).unwrap();
        assert_eq!(
            arrived,
            req.amount_in - withheld(bench, before, req.amount_in),
            "{what}: what reached the vault"
        );
        let gross = before.quote_reserve - after.quote_reserve;
        assert_eq!(gross - req.amount_out, sol_fee, "{what}: the fee of a sale");
        assert_eq!(
            after.base_reserve - before.base_reserve,
            arrived - coin_fee,
            "{what}: the coin into the curve"
        );
        assert_eq!((logged.base_in, logged.quote_out), (arrived, gross));
    }
    let units = ran.leg_units();
    assert!(
        units <= u64::from(ran.leg.compute_units),
        "{what}: burnt {units} of the {} declared",
        ran.leg.compute_units
    );
    Done {
        units,
        declared: ran.leg.compute_units,
    }
}

/// **What a transfer of `amount` of a pool's coin withholds where the
/// trader bears it**: on a Pro pool, the coin's own fee for it at the
/// bench's epoch; nothing on a standard pool, whose program takes back
/// what is withheld in the same instruction.
fn withheld(bench: &Bench, pool: &PoolState, amount: u64) -> u64 {
    if PoolKind::of(pool.kind) != Some(PoolKind::Pro) {
        return 0;
    }
    let mint = bench.account(&pool.base_mint).unwrap();
    dad_token::mint::transfer_fee_config(&mint.data)
        .unwrap()
        .map_or(0, |config| config.fee(amount, bench.clock().epoch).unwrap())
}

/// The two ways across a pool and their amounts.
fn ways(pool: &dyn Pool) -> [(Address, &'static [u64]); 2] {
    let pair = pool.pair();
    [(pair.quote.mint, &BUYS), (pair.base.mint, &SALES)]
}

/// **A case holds what its swaps read and name**: every account the
/// module reads for a quote and every account a leg names, for each of
/// the bench's wallets, was recorded or asked for at the slot and found
/// absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for (input, _) in ways(&*pool) {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
                let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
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
    assert_eq!((read, named), (40, 1_840));
}

/// **A swap pays what the module quoted, to the atom**, each way, over a
/// ladder of amounts on every recorded pool; the fee the quote states is
/// what the program logs and what the pool's reserves leave; the leg
/// burns no more than it declares.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut swaps, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0u64);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for (input, amounts) in ways(&*pool) {
            for &amount in amounts {
                if quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_err() {
                    refused += 1;
                    continue;
                }
                let mut bench = fresh.clone();
                let done = held(&name, &case, &mut bench, &input, amount);
                let permille = done.units * 1_000 / u64::from(done.declared);
                least = least.min(permille);
                most = most.max(permille);
                swaps += 1;
            }
        }
    }
    assert_eq!((swaps, refused), (55, 5));
    // What the legs burnt of what they declared, in thousandths.
    assert_eq!((least, most), (834, 883));
}

/// **The same swap of another amount, written where the leg says its
/// input is, is the swap of that amount**: the program pays the module's
/// quote of it to the atom.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut written = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for (input, amounts) in ways(&*pool) {
            let (asked, traded) = (amounts[1], amounts[3]);
            let what = format!("{name}: {traded} of {input}");
            let quoted = quote(&fresh, &*pool, &input, traded, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, asked, 1, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, traded)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted.amount),
                "{what}"
            );
            written += 1;
        }
    }
    assert_eq!(written, 10);
}

/// **A leg for another wallet pays that wallet**, each way: the program
/// takes the token account the instruction names, whoever owns it.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for (input, amounts) in ways(&*pool) {
            assert!(MODULE.info().pays_another_wallet(&pool.pair(), &input));
            let amount = amounts[3];
            let what = format!("{name}: {amount} of {input} for another wallet");
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let mut bench = fresh.clone();
            let req = LegReq {
                recipient: ANOTHER,
                ..request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn)
            };
            let before = state(&bench, &pool.key());
            one_atom_short(&bench, &*pool, &req, UNDER_THE_MINIMUM)
                .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
            let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
            let output = pool.pair().other(&input).unwrap();
            let theirs = dad_token::pda::ata(&ANOTHER, &output.token_program, &output.mint);
            assert_eq!(Some(ran.leg.destination), theirs, "{what}");
            let buy = input == pool.pair().quote.mint;
            check_ran(
                &what,
                &bench,
                &case,
                &*pool,
                &req,
                &ran,
                &before,
                buy,
                (quoted.fee_amount, quoted.fee_mint),
            );
            paid += 1;
        }
    }
    assert_eq!(paid, 10);
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the amounts the trader's, each way.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut paid = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for (input, amounts) in ways(&*pool) {
            let mut bench = fresh.clone();
            bench.payer = ANOTHER;
            let what = format!("{name}: {input}, another payer");
            held_on(&what, &case, &mut bench, &*pool, &input, amounts[3], &fresh);
            paid += 1;
        }
    }
    assert_eq!(paid, 10);
}

/// **A leg sent alone runs**: where its token accounts are there
/// already, the leg with nothing beside it is run with the flags it
/// gives, each way.
#[test]
fn a_leg_sent_alone_runs_with_the_flags_it_gives() {
    let mut alone = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for (input, amounts) in ways(&*pool) {
            let amount = amounts[3];
            let what = format!("{name}: {amount} of {input}, alone");
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            let before = state(&bench, &pool.key());
            let ran = swap_alone(&mut bench, &*pool, &req)
                .unwrap()
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let buy = input == pool.pair().quote.mint;
            check_ran(
                &what,
                &bench,
                &case,
                &*pool,
                &req,
                &ran,
                &before,
                buy,
                (quoted.fee_amount, quoted.fee_mint),
            );
            alone += 1;
        }
    }
    assert_eq!(alone, 10);
}

/// **A minimum of zero is the request's, and the program takes it**: the
/// leg writes zero, and the program pays the quote, each way. A sale too
/// small to pay an atom runs too, and pays nothing: the module quotes no
/// swap that pays nothing (`no_depth`).
#[test]
fn a_minimum_of_zero_is_the_requests_and_the_program_takes_it() {
    let mut zero = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for (input, amounts) in ways(&*pool) {
            let amount = amounts[3];
            let quoted =
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, 0, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
            let at = usize::from(dad_venue_heaven::trade::MIN_OUT_AT);
            assert_eq!(&ran.leg.swap.data[at..at + 8], &[0; 8], "{name}");
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted.amount),
                "{name}"
            );
            zero += 1;
        }
        // An atom of the coin pays nothing: no quote, and the program
        // runs it.
        let coin = pool.pair().base.mint;
        assert_eq!(
            quote(&fresh, &*pool, &coin, 1, Mode::ExactIn, Walk::WIDEST),
            Err(Refusal::NoDepth),
            "{name}"
        );
        let mut bench = fresh.clone();
        let req = request(&bench, &*pool, &coin, 1, 0, Mode::ExactIn);
        let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
        assert_eq!(ran.outcome.token_delta(&ran.leg.destination), 0, "{name}");
        zero += 1;
    }
    assert_eq!(zero, 15);
}

/// **No swap pins its output**: the module quotes none and builds none,
/// and its descriptor says so of every pool.
#[test]
fn the_venue_pins_no_output() {
    let mut held_pools = 0;
    for (name, case, bench) in recorded(CASES) {
        let pool = open(&bench, &case);
        for (input, amounts) in ways(&*pool) {
            assert!(matches!(
                quote(
                    &bench,
                    &*pool,
                    &input,
                    amounts[3],
                    Mode::ExactOut,
                    Walk::WIDEST
                ),
                Err(Refusal::Unsupported(_))
            ));
            let req = request(&bench, &*pool, &input, amounts[3], 1, Mode::ExactOut);
            assert!(matches!(
                pool.leg(&req, &bench.chain(), &bench.clock()),
                Err(dad_venue::Decline::ExactOutShape(_))
            ));
        }
        for (input, amounts) in ways(&*pool) {
            let req = request(&bench, &*pool, &input, amounts[3], 1, Mode::ExactIn);
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &bench.chain(),
                &bench.clock(),
            )
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        }
        held_pools += 1;
    }
    assert_eq!(held_pools, 5);
}

/// **What the module refuses for a pool's state, the program refuses**,
/// on states written over every recorded pool: the same swap, built on
/// the pool as recorded for an atom out, is sent to the pool as written.
/// The refusal is the program's own; where it is a token program's, the
/// one the program calls.
#[test]
fn what_the_module_refuses_for_the_pools_state_the_program_refuses() {
    let (mut refused, mut stopped) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = state(&fresh, &key);
        let clock = fresh.clock();
        let config = pool.config;
        let mut written: Vec<(&str, Bench, bool, bool)> = Vec::new();
        let mut put = |what, change: &dyn Fn(&mut Bench), buy, sell| {
            let mut bench = fresh.clone();
            change(&mut bench);
            written.push((what, bench, buy, sell));
        };
        put("swaps disabled", &|b| write(b, &key, 922, &[0]), true, true);
        put(
            "not open yet",
            &|b| {
                write(
                    b,
                    &key,
                    72,
                    &(clock.unix_timestamp as u64 + 1).to_le_bytes(),
                )
            },
            true,
            true,
        );
        if PoolKind::of(pool.kind) == Some(PoolKind::Standard) {
            put(
                "its first slot",
                &|b| write(b, &key, 632, &clock.slot.to_le_bytes()),
                true,
                true,
            );
        }
        put(
            "a price of nothing",
            &|b| write(b, &SOL_USD_FEED, 216, &0i128.to_le_bytes()),
            true,
            true,
        );
        put(
            "a price under nothing",
            &|b| write(b, &SOL_USD_FEED, 216, &(-1i128).to_le_bytes()),
            true,
            true,
        );
        put(
            "no SOL left unlent",
            &|b| write(b, &config, 32, &0u64.to_le_bytes()),
            false,
            true,
        );
        put(
            "the coin's vault short",
            &|b| write(b, &pool.base_vault, 64, &0u64.to_le_bytes()),
            true,
            false,
        );
        if PoolKind::of(pool.kind) == Some(PoolKind::Standard) {
            // Every cap under the market cap: the Pro pool's is nothing,
            // and no cap is under it.
            let (fees, base) = fees_at(&fresh, &case);
            put(
                "a group asked past its tiers",
                &|b| {
                    for i in 0..4 {
                        write(b, &fees, base + 16 * i, &tier(0, 100, 100));
                    }
                    write(b, &fees, base + 64, &5u64.to_le_bytes());
                },
                true,
                true,
            );
            put(
                "a wallet's cap",
                &|b| write(b, &config, 72, &(u64::MAX - 1).to_le_bytes()),
                true,
                false,
            );
        }
        for (what, bench, buy, sell) in &written {
            let opened = MODULE
                .open(&Candidate::account(key), &bench.chain())
                .unwrap();
            // Only the byte that enables swaps stops the pool by its
            // bytes; the rest are the clock's or another account's.
            let by_its_bytes = *what != "swaps disabled";
            trades_by_its_bytes(
                &MODULE,
                bench,
                &*opened,
                by_its_bytes,
                &format!("{name}: {what}"),
            )
            .unwrap_or_else(|why| panic!("{why}"));
            stopped += u32::from(!by_its_bytes);
            let built = open(&fresh, &case);
            for (input, amounts) in ways(&*built) {
                let is_buy = input == built.pair().quote.mint;
                if (is_buy && !buy) || (!is_buy && !sell) {
                    continue;
                }
                let amount = amounts[3];
                let w = format!("{name}: {what}, {amount} of {input}");
                assert!(
                    quote(bench, &*opened, &input, amount, Mode::ExactIn, Walk::WIDEST).is_err(),
                    "{w}: quoted"
                );
                let req = request(&fresh, &*built, &input, amount, 1, Mode::ExactIn);
                let leg = built.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                let mut sent = bench.clone();
                let side = built.pair().side(&input).unwrap();
                let trader = sent.trader;
                sent.fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
                let why = sent
                    .run(&leg)
                    .err()
                    .unwrap_or_else(|| panic!("{w}: the program ran it"));
                let tokens = [
                    dad_token::address::TOKEN_PROGRAM,
                    dad_token::address::TOKEN_2022_PROGRAM,
                ];
                assert!(
                    is_an_error_of(&why, &program::PROGRAM)
                        || why.contains("ProgramFailedToComplete")
                        || tokens.iter().any(|t| is_an_error_of(&why, t)),
                    "{w}: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!((refused, stopped), (70, 5));
}

/// **A sale may take all the SOL its config's pools have not lent out,
/// and not a lamport more**, on every recorded pool: written to what the
/// sale's curve gives, the program pays the module's quote; a lamport
/// less, the module has no quote and the program refuses the sale.
#[test]
fn a_sale_takes_no_more_sol_than_its_config_has_not_lent_out() {
    let (mut paid, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let config = state(&fresh, &key).config;
        let pool = open(&fresh, &case);
        let coin = pool.pair().base.mint;
        let amount = SALES[3];
        let sale = dad_venue::Query {
            accounts: &fresh.chain(),
            clock: &fresh.clock(),
            input: coin,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        };
        let Ok(swap) = HeavenPool::at(key, &fresh.chain()).unwrap().swap(&sale) else {
            continue;
        };
        let mut at = fresh.clone();
        write(&mut at, &config, 32, &swap.sol_on_curve.to_le_bytes());
        held(&format!("{name}: all of it"), &case, &mut at, &coin, amount);
        paid += 1;
        let mut short = fresh.clone();
        write(
            &mut short,
            &config,
            32,
            &(swap.sol_on_curve - 1).to_le_bytes(),
        );
        let opened = open(&short, &case);
        assert_eq!(
            quote(&short, &*opened, &coin, amount, Mode::ExactIn, Walk::WIDEST),
            Err(Refusal::NoDepth),
            "{name}"
        );
        let req = request(&fresh, &*pool, &coin, amount, 1, Mode::ExactIn);
        let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
        let trader = short.trader;
        let side = pool.pair().base;
        short
            .fund(&trader, &coin, &side.token_program, amount)
            .unwrap();
        let why = short.run(&leg).expect_err("the program ran it");
        assert!(why.contains("ProgramFailedToComplete"), "{name}: {why}");
        refused += 1;
    }
    assert_eq!((paid, refused), (5, 5));
}

/// **A Pro pool trades in the slot it was created in**, where a standard
/// pool does not: on the recorded Pro pool written as created in the
/// bench's slot, each way, the program pays the module's quote.
#[test]
fn a_pro_pool_trades_in_the_slot_it_was_created_in() {
    let (case, fresh) = recorded(PRO)
        .into_iter()
        .map(|(_, c, b)| (c, b))
        .next()
        .unwrap();
    let key = pool_of(&case);
    let mut bench = fresh.clone();
    let slot = bench.clock().slot;
    write(&mut bench, &key, 632, &slot.to_le_bytes());
    let pool = open(&bench, &case);
    let mut swaps = 0;
    for (input, amounts) in ways(&*pool) {
        let amount = amounts[3];
        let mut b = bench.clone();
        held("heaven-pro, its first slot", &case, &mut b, &input, amount);
        swaps += 1;
    }
    assert_eq!(swaps, 2);
}

/// **A Pro pool's swaps are its own instructions**: on the recorded Pro
/// pool the program refuses `buy` and `sell`, each way, and on a standard
/// pool `pro_buy` and `pro_sell`; each pool's own runs (the other proofs).
#[test]
fn each_kind_of_pool_is_refused_the_others_instructions() {
    use dad_venue_heaven::program::instruction;
    let mut refused = 0;
    for name in ["heaven-pro", "heaven-sol"] {
        let (case, fresh) = recorded(name)
            .into_iter()
            .map(|(_, c, b)| (c, b))
            .next()
            .unwrap();
        let pool = open(&fresh, &case);
        for (input, amounts) in ways(&*pool) {
            let buy = input == pool.pair().quote.mint;
            let other = match (name == PRO, buy) {
                (true, true) => instruction::BUY,
                (true, false) => instruction::SELL,
                (false, true) => instruction::PRO_BUY,
                (false, false) => instruction::PRO_SELL,
            };
            let req = request(&fresh, &*pool, &input, amounts[3], 1, Mode::ExactIn);
            let mut leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            leg.swap.data[..8].copy_from_slice(&other);
            let mut bench = fresh.clone();
            let side = pool.pair().side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, amounts[3])
                .unwrap();
            let why = bench.run(&leg).expect_err("the program ran it");
            assert!(why.contains("ProgramFailedToComplete"), "{name}: {why}");
            refused += 1;
        }
    }
    assert_eq!(refused, 4);
}

/// **A config that caps what a wallet holds limits a buy by what the
/// receiving wallet holds**: the module has no quote for a buy on it; the
/// program runs the leg built on the pool as recorded, with a minimum of
/// an atom, and pays a fraction of the uncapped quote.
#[test]
fn a_capped_config_limits_a_buy_by_what_the_wallet_holds() {
    let (case, fresh) = recorded("heaven-sol")
        .into_iter()
        .map(|(_, c, b)| (c, b))
        .next()
        .unwrap();
    let key = pool_of(&case);
    let config = state(&fresh, &key).config;
    let pool = open(&fresh, &case);
    let uncapped = quote(
        &fresh,
        &*pool,
        &WRAPPED_SOL_MINT,
        BUYS[3],
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap()
    .amount;
    let mut bench = fresh.clone();
    write(&mut bench, &config, 72, &429_496_729_700u64.to_le_bytes());
    let capped = open(&bench, &case);
    assert!(matches!(
        quote(
            &bench,
            &*capped,
            &WRAPPED_SOL_MINT,
            BUYS[3],
            Mode::ExactIn,
            Walk::WIDEST
        ),
        Err(Refusal::Unsupported(_))
    ));
    let req = request(&fresh, &*pool, &WRAPPED_SOL_MINT, BUYS[3], 1, Mode::ExactIn);
    let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
    let trader = bench.trader;
    bench
        .fund(
            &trader,
            &WRAPPED_SOL_MINT,
            &dad_token::address::TOKEN_PROGRAM,
            BUYS[3],
        )
        .unwrap();
    let ran = bench.run(&leg).unwrap();
    let paid = ran.token_delta(&leg.destination);
    // A SOL buys 24,519,949,602,291,287 atoms uncapped, and 429,509,159,963
    // under a cap of 429,496,729,700.
    assert_eq!((uncapped, paid), (24_519_949_602_291_287, 429_509_159_963));
}

/// **A wallet's token account whose address was funded beforehand** is
/// no token account: a system account holding lamports and no data. The
/// program creates nothing inside a swap: it takes the wallet's two token
/// accounts as they are, and the leg names them among the token accounts
/// its assembler creates first. On the standard pool and on the Pro
/// pool, a buy whose destination's address holds a lamport, exactly the
/// rent of the account the associated token program makes there, or that
/// and a million lamports more, by a trader that pays and with another
/// payer:
///
/// - sent as the bench sends a leg, its token accounts created first,
///   the swap pays the quote, the payer gives the fee and what the
///   address lacks of its rent and nothing else, a trader who is not the
///   payer gives nothing but the swap's input, and the account keeps the
///   lamports it had where they were more than its rent;
/// - sent alone, with no creation beside it, the program refuses the
///   swap (its error 3007, an account of another program where it wants
///   one of a token program's); and where nothing is at the address, it
///   refuses it too (3012, an account not initialized): no swap creates
///   a token account, so a leg declares no rent and no compute for one.
#[test]
fn a_token_account_whose_address_was_funded_beforehand_is_created_before_the_swap() {
    let mut runs = 0;
    for name in ["heaven-sol", "heaven-pro"] {
        let (case, fresh) = recorded(name)
            .into_iter()
            .map(|(_, c, b)| (c, b))
            .next()
            .unwrap();
        let pool = open(&fresh, &case);
        let coin = pool.pair().base;
        let mint = fresh.account(&coin.mint).unwrap();
        let len = dad_token::mint::token_account_len(&mint.data, &coin.token_program)
            .unwrap()
            .unwrap();
        let rent = dad_token::rent::exempt(len, case.rent_lamports_per_byte);
        let amount = BUYS[3];
        let quoted = quote(
            &fresh,
            &*pool,
            &WRAPPED_SOL_MINT,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        for another_payer in [false, true] {
            for funded in [1, rent, rent + 1_000_000] {
                let what = format!("{name}: {funded} lamports, another payer {another_payer}");
                let mut bench = fresh.clone();
                if another_payer {
                    bench.payer = ANOTHER;
                }
                let req = LegReq {
                    payer: bench.payer,
                    ..request(
                        &bench,
                        &*pool,
                        &WRAPPED_SOL_MINT,
                        amount,
                        quoted.amount,
                        Mode::ExactIn,
                    )
                };
                let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                assert_eq!((leg.payer_rent, leg.before.len()), (0, 0), "{what}");
                bench
                    .svm
                    .set_account(
                        leg.destination,
                        solana_account::Account {
                            lamports: funded,
                            data: Vec::new(),
                            owner: dad_token::address::SYSTEM_PROGRAM,
                            executable: false,
                            rent_epoch: u64::MAX,
                        },
                    )
                    .unwrap();
                let trader = bench.trader;
                bench
                    .fund(
                        &trader,
                        &WRAPPED_SOL_MINT,
                        &dad_token::address::TOKEN_PROGRAM,
                        amount,
                    )
                    .unwrap();
                let mut alone = bench.clone();
                let ran = bench
                    .run(&leg)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    ran.token_delta(&leg.destination),
                    i128::from(quoted.amount),
                    "{what}"
                );
                let lacks = i128::from(rent.saturating_sub(funded));
                assert_eq!(
                    -ran.lamport_delta(&bench.payer),
                    i128::from(ran.fee) + lacks,
                    "{what}: the payer"
                );
                if another_payer {
                    assert_eq!(ran.lamport_delta(&trader), 0, "{what}: the trader");
                }
                assert_eq!(
                    bench.account(&leg.destination).unwrap().lamports,
                    rent.max(funded),
                    "{what}: the account"
                );
                // Alone: the program does not take the address for the
                // trader's account, and refuses the swap.
                let why = alone
                    .run_alone(&leg)
                    .expect_err("the program ran a swap into a system account");
                assert!(
                    is_the_venues(&why, &program::PROGRAM, OWNED_BY_ANOTHER_PROGRAM),
                    "{what}, alone: {why}"
                );
                runs += 1;
            }
        }
    }
    // And where nothing is at the address, the leg alone is refused.
    for name in ["heaven-sol", "heaven-pro"] {
        let (case, fresh) = recorded(name)
            .into_iter()
            .map(|(_, c, b)| (c, b))
            .next()
            .unwrap();
        let pool = open(&fresh, &case);
        let amount = BUYS[3];
        let mut bench = fresh.clone();
        let req = request(&bench, &*pool, &WRAPPED_SOL_MINT, amount, 1, Mode::ExactIn);
        let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
        assert!(bench.account(&leg.destination).is_none(), "{name}");
        let trader = bench.trader;
        bench
            .fund(
                &trader,
                &WRAPPED_SOL_MINT,
                &dad_token::address::TOKEN_PROGRAM,
                amount,
            )
            .unwrap();
        let why = bench
            .run_alone(&leg)
            .expect_err("the program ran a swap into no account");
        assert!(
            is_the_venues(&why, &program::PROGRAM, NOT_INITIALIZED),
            "{name}: {why}"
        );
        runs += 1;
    }
    assert_eq!(runs, 14);
}

/// **Where the module refuses and the program trades**: a buy or a sale
/// that pays nothing, which the program runs and pays nothing for, on
/// every recorded pool; and the limit the program refuses a swap past is
/// its own error, `0x177d`.
#[test]
fn the_programs_limit_is_its_own_error() {
    let (case, fresh) = recorded("heaven-sol")
        .into_iter()
        .map(|(_, c, b)| (c, b))
        .next()
        .unwrap();
    let pool = open(&fresh, &case);
    let coin = pool.pair().base.mint;
    let quoted = quote(&fresh, &*pool, &coin, SALES[3], Mode::ExactIn, Walk::WIDEST).unwrap();
    let req = request(
        &fresh,
        &*pool,
        &coin,
        SALES[3],
        quoted.amount,
        Mode::ExactIn,
    );
    let why = one_atom_short(&fresh, &*pool, &req, UNDER_THE_MINIMUM).unwrap();
    assert!(
        is_the_venues(&why, &program::PROGRAM, UNDER_THE_MINIMUM),
        "{why}"
    );
}

/// **The row's rules are where the program reads its minimum**, as the
/// `swap` program writes a route's running floor there: on every pool,
/// each way, the leg built for a minimum of nothing is the instruction
/// of one of the row's rules, of its length, with nothing where the rule
/// says its minimum is. Written there, the quote is paid to the atom, and
/// an atom more is refused by the program with its own error. The row
/// holds three rules and the program has four instructions: a Pro pool's
/// sale (`pro_sell`) is the one it does not name, and keeps its own
/// minimum inside a route.
#[test]
fn the_rows_rules_are_where_the_program_reads_its_minimum() {
    let rules = MODULE.row().rules;
    let (mut named, mut unnamed) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        for (input, amounts) in ways(&*pool) {
            let amount = amounts[3];
            let what = format!("{name}: {amount} of {input}");
            let req = request(&fresh, &*pool, &input, amount, 0, Mode::ExactIn);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let Some(rule) = rules.iter().find(|rule| leg.swap.data[..8] == rule.disc) else {
                assert_eq!(leg.swap.data[..8], program::instruction::PRO_SELL, "{what}");
                unnamed += 1;
                continue;
            };
            assert_eq!(leg.swap.data.len(), usize::from(rule.data_len), "{what}");
            let at = usize::from(rule.min_off);
            assert_eq!(leg.swap.data[at..at + 8], [0; 8], "{what}");
            let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                .unwrap()
                .amount;
            let at_quote = request(&fresh, &*pool, &input, amount, quoted, Mode::ExactIn);
            let mut floored = leg.clone();
            floored.swap.data[at..at + 8].copy_from_slice(&(quoted + 1).to_le_bytes());
            venue_refuses(&fresh, &*pool, &at_quote, &floored, UNDER_THE_MINIMUM)
                .unwrap_or_else(|why| panic!("{what}: an atom over the quote: {why}"));
            let mut exact = leg.clone();
            exact.swap.data[at..at + 8].copy_from_slice(&quoted.to_le_bytes());
            let mut bench = fresh.clone();
            let side = pool.pair().side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, amount)
                .unwrap();
            let outcome = bench
                .run(&exact)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                outcome.token_delta(&exact.destination),
                i128::from(quoted),
                "{what}"
            );
            named += 1;
        }
    }
    assert_eq!((named, unnamed), (9, 1));
}

/// The fees of a market cap: a tier at `cap` of 100 bps both ways, and
/// one of 25 past it, in the first group of the pool's fees.
fn two_tiers(bench: &mut Bench, case: &Case, cap: u64) {
    let (at, base) = fees_at(bench, case);
    write(bench, &at, base, &tier(cap, 100, 100));
    write(bench, &at, base + 16, &tier(u64::MAX, 25, 25));
    write(bench, &at, base + 64, &2u64.to_le_bytes());
}

/// **The market cap chooses the fees as the program counts it**, in
/// floating point: on states written over a recorded pool whose market
/// caps are within a part in 10⁸ of a whole dollar, either side of it,
/// with a tier whose cap is that dollar and the one under it, every buy
/// pays the module's quote to the atom. Of the 22 states, 12 are ones
/// where the exact quotient, floored, is another dollar than the
/// program's.
#[test]
fn the_market_cap_chooses_the_fees_as_the_program_counts_it() {
    /// The quote reserve, the coin's reserve, the coin's supply, the
    /// feed's answer, the coin's decimals, and the dollar the market cap
    /// is near.
    const NEAR: [(u64, u64, u64, i128, u8, u64); 22] = [
        (
            903231286071,
            65670462648394832,
            1914601500356876,
            29080915251,
            9,
            7658,
        ),
        (
            903231286071,
            65670462648394832,
            2871902250535314,
            29080915251,
            9,
            11487,
        ),
        (
            1321673859791,
            67172583418485268,
            1121067557845025,
            11487951052,
            9,
            2534,
        ),
        (
            903231286071,
            65670462648394832,
            6701105251249066,
            29080915251,
            9,
            26803,
        ),
        (
            1316470876152,
            257530151542738677,
            1262457130915491,
            3161042648,
            8,
            204,
        ),
        (
            1316470876152,
            257530151542738677,
            2104095218192485,
            3161042648,
            8,
            340,
        ),
        (
            1316470876152,
            257530151542738677,
            2945733305469479,
            3161042648,
            8,
            476,
        ),
        (
            187119891099,
            114584984426977060,
            10655811966970581,
            18251631822,
            9,
            3176,
        ),
        (
            187119891099,
            114584984426977060,
            21311623933941162,
            18251631822,
            9,
            6352,
        ),
        (
            187119891099,
            114584984426977060,
            31967435900911743,
            18251631822,
            9,
            9528,
        ),
        (
            187119891099,
            114584984426977060,
            53279059834852905,
            18251631822,
            9,
            15880,
        ),
        (
            1279796851375,
            737062179473666137,
            2190420130585525,
            22874674357,
            9,
            870,
        ),
        (
            903231286071,
            65670462648394832,
            1066306528992175,
            29080915251,
            9,
            4265,
        ),
        (
            1922881500478,
            343896775412203181,
            1291905687219414,
            9095155778,
            9,
            657,
        ),
        (
            166272962243,
            247454231759972785,
            3568611889837440,
            26606920484,
            8,
            638,
        ),
        (
            293012433102,
            492062793584805820,
            9610521864134584,
            29478310612,
            6,
            1687,
        ),
        (
            1608180358831,
            410069828467807006,
            2038356429551180,
            13572900754,
            9,
            1085,
        ),
        (
            545919565149,
            105674838162784445,
            4074916892462485,
            8051816688,
            9,
            1695,
        ),
        (
            1752432779572,
            929885077494246271,
            1537879707882195,
            18286955720,
            8,
            530,
        ),
        (
            256348091827,
            429213697205816901,
            2911387431352954,
            5635981472,
            9,
            98,
        ),
        (
            1108093013030,
            563857844664538583,
            8693120243569765,
            13667988619,
            9,
            2335,
        ),
        (
            1893416014279,
            607670886775484936,
            1061332275782012,
            12307374662,
            9,
            407,
        ),
    ];
    let (case, fresh) = recorded("heaven-sol")
        .into_iter()
        .map(|(_, c, b)| (c, b))
        .next()
        .unwrap();
    let key = pool_of(&case);
    let pool = state(&fresh, &key);
    let (mut swaps, mut floored_otherwise, mut low) = (0, 0, 0);
    for (quote_reserve, base_reserve, supply, answer, decimals, dollar) in NEAR {
        let exact = u128::from(quote_reserve) * u128::from(supply) * answer as u128
            / (u128::from(base_reserve) * 10u128.pow(17));
        for cap in [dollar - 1, dollar] {
            let mut bench = fresh.clone();
            write(&mut bench, &key, 456, &base_reserve.to_le_bytes());
            write(&mut bench, &key, 464, &quote_reserve.to_le_bytes());
            write(&mut bench, &key, 824, &[decimals]);
            write(&mut bench, &pool.base_mint, 36, &supply.to_le_bytes());
            write(&mut bench, &SOL_USD_FEED, 216, &answer.to_le_bytes());
            // The reserves are written, and so is what backs them.
            write(
                &mut bench,
                &pool.base_vault,
                64,
                &base_reserve.to_le_bytes(),
            );
            two_tiers(&mut bench, &case, cap);
            let what = format!("{dollar} under a cap of {cap}");
            let opened = open(&bench, &case);
            let quoted = quote(
                &bench,
                &*opened,
                &WRAPPED_SOL_MINT,
                1_000_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            low += u32::from(quoted.fee_amount == 11_000_000);
            held(&what, &case, &mut bench, &WRAPPED_SOL_MINT, 1_000_000_000);
            swaps += 1;
        }
        // The floored quotient's dollar against the program's: the
        // module's tier is the program's at both caps.
        let module_low_at_dollar_minus_one = {
            let mut bench = fresh.clone();
            write(&mut bench, &key, 456, &base_reserve.to_le_bytes());
            write(&mut bench, &key, 464, &quote_reserve.to_le_bytes());
            write(&mut bench, &key, 824, &[decimals]);
            write(&mut bench, &pool.base_mint, 36, &supply.to_le_bytes());
            write(&mut bench, &SOL_USD_FEED, 216, &answer.to_le_bytes());
            write(
                &mut bench,
                &pool.base_vault,
                64,
                &base_reserve.to_le_bytes(),
            );
            two_tiers(&mut bench, &case, dollar - 1);
            let opened = open(&bench, &case);
            quote(
                &bench,
                &*opened,
                &WRAPPED_SOL_MINT,
                1_000_000_000,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap()
            .fee_amount
                == 11_000_000
        };
        let exact_low = exact <= u128::from(dollar - 1);
        floored_otherwise += u32::from(exact_low != module_low_at_dollar_minus_one);
    }
    assert_eq!((swaps, low, floored_otherwise), (44, 26, 12));
}

/// **Every group of fees is charged as the program charges it**, on
/// states written over every recorded pool: a group of each charged kind
/// switched on, the protocol's share of the creator's fee at half of a
/// swap (it moves nothing), a group counting five tiers whose first
/// answers, and the market cap moved past a cap by the price of SOL. Each
/// way, every swap pays the module's quote to the atom and its fee is
/// what the program logs.
#[test]
fn every_group_of_fees_is_charged_as_the_program_charges_it() {
    let mut swaps = 0;
    for (name, case, fresh) in recorded(CASES) {
        let (at, base) = fees_at(&fresh, &case);
        let one = 1u64.to_le_bytes();
        let five = 5u64.to_le_bytes();
        let group = |g: usize| base + 72 * g;
        let writes: [(&str, Writes); 6] = [
            (
                "group 1",
                vec![
                    (at, group(1), tier(u64::MAX, 50, 70).to_vec()),
                    (at, group(1) + 64, one.to_vec()),
                ],
            ),
            (
                "group 2",
                vec![
                    (at, group(2), tier(u64::MAX, 11, 13).to_vec()),
                    (at, group(2) + 64, one.to_vec()),
                ],
            ),
            (
                "group 3",
                vec![
                    (at, group(3), tier(u64::MAX, 5_000, 5_000).to_vec()),
                    (at, group(3) + 64, one.to_vec()),
                ],
            ),
            (
                "group 4",
                vec![
                    (at, group(4), tier(u64::MAX, 15, 35).to_vec()),
                    (at, group(4) + 64, one.to_vec()),
                ],
            ),
            (
                "five tiers counted",
                vec![
                    (at, group(1), tier(u64::MAX, 7, 9).to_vec()),
                    (at, group(1) + 64, five.to_vec()),
                ],
            ),
            (
                "SOL at forty times",
                vec![(
                    SOL_USD_FEED,
                    216,
                    (7_264_365_787i128 * 40).to_le_bytes().to_vec(),
                )],
            ),
        ];
        for (what, bytes) in &writes {
            let mut bench = fresh.clone();
            for (key, offset, value) in bytes {
                write(&mut bench, key, *offset, value);
            }
            let pool = open(&bench, &case);
            for (input, amounts) in ways(&*pool) {
                for &amount in &amounts[1..4] {
                    if quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_err() {
                        continue;
                    }
                    let mut b = bench.clone();
                    held(&format!("{name}: {what}"), &case, &mut b, &input, amount);
                    swaps += 1;
                }
            }
        }
    }
    assert_eq!(swaps, 174);
}

/// Bytes written over accounts of the bench: where, and what.
type Writes = Vec<(Address, usize, Vec<u8>)>;

/// The value of a mint's `TransferFeeConfig`, where it has one.
fn transfer_fee_at(mint: &[u8]) -> Option<usize> {
    let mut at = 166;
    while at + 4 <= mint.len() {
        let kind = u16::from_le_bytes([mint[at], mint[at + 1]]);
        let len = usize::from(u16::from_le_bytes([mint[at + 2], mint[at + 3]]));
        if kind == 1 {
            return Some(at + 4);
        }
        at += 4 + len;
    }
    None
}

/// **A coin that withholds a part of each transfer is traded whole**: on
/// every recorded pool whose coin carries the extension, its newer
/// schedule written to 3 % from epoch 0 with no maximum, each way, the
/// program pays the module's quote to the atom: what the coin's
/// schedule would withhold, the program takes back with the pool's
/// config. Where another authority than the config may take it back, the
/// module prices nothing and the program refuses the swap.
#[test]
fn a_coin_that_withholds_is_traded_whole() {
    let (mut swaps, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = state(&fresh, &key);
        let mint = fresh.account(&pool.base_mint).unwrap();
        let Some(value) = transfer_fee_at(&mint.data) else {
            continue;
        };
        let mut schedule = Vec::new();
        schedule.extend_from_slice(&0u64.to_le_bytes());
        schedule.extend_from_slice(&u64::MAX.to_le_bytes());
        schedule.extend_from_slice(&300u16.to_le_bytes());
        let mut bench = fresh.clone();
        write(&mut bench, &pool.base_mint, value + 90, &schedule);
        let opened = open(&bench, &case);
        for (input, amounts) in ways(&*opened) {
            for &amount in &amounts[1..5] {
                if quote(
                    &bench,
                    &*opened,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .is_err()
                {
                    continue;
                }
                let mut b = bench.clone();
                held(&format!("{name}: 3 %"), &case, &mut b, &input, amount);
                swaps += 1;
            }
        }
        let mut other = bench.clone();
        write(
            &mut other,
            &pool.base_mint,
            value + 32,
            WRAPPED_SOL_MINT.as_ref(),
        );
        let opened = open(&other, &case);
        for (input, amounts) in ways(&*opened) {
            assert!(matches!(
                quote(
                    &other,
                    &*opened,
                    &input,
                    amounts[3],
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::Unsupported(_))
            ));
            let built = open(&fresh, &case);
            let req = request(&fresh, &*built, &input, amounts[3], 1, Mode::ExactIn);
            let leg = built.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let side = built.pair().side(&input).unwrap();
            let trader = other.trader;
            let mut sent = other.clone();
            sent.fund(&trader, &input, &side.token_program, amounts[3])
                .unwrap();
            let why = sent.run(&leg).expect_err("the program ran it");
            assert!(
                is_an_error_of(&why, &dad_token::address::TOKEN_2022_PROGRAM),
                "{name}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!((swaps, refused), (32, 8));
}

/// The type of the extension of a mint that withholds a part of each
/// transfer.
const TRANSFER_FEE_CONFIG: u16 = 1;

/// A schedule of a transfer fee: the epoch it applies from, its most, and
/// its rate in basis points.
type Schedule = (u64, u64, u16);

/// The value of a `TransferFeeConfig`: both its authorities `authority`,
/// nothing withheld yet, its older and its newer schedule.
fn fee_config(authority: &Address, older: Schedule, newer: Schedule) -> Vec<u8> {
    let mut value = Vec::new();
    value.extend_from_slice(authority.as_ref());
    value.extend_from_slice(authority.as_ref());
    value.extend_from_slice(&0u64.to_le_bytes());
    for (epoch, most, bps) in [older, newer] {
        value.extend_from_slice(&epoch.to_le_bytes());
        value.extend_from_slice(&most.to_le_bytes());
        value.extend_from_slice(&bps.to_le_bytes());
    }
    value
}

/// An extension as Token-2022 writes it: its type, its length, its value.
fn tlv(out: &mut Vec<u8>, kind: u16, value: &[u8]) {
    out.extend_from_slice(&kind.to_le_bytes());
    out.extend_from_slice(&u16::try_from(value.len()).unwrap().to_le_bytes());
    out.extend_from_slice(value);
}

/// **A pool's coin written with `extensions`**, in that order after the
/// mint's first 82 bytes (none: a mint of 82 bytes), and its vault as an
/// account of such a mint is: `ImmutableOwner`, and `TransferFeeAmount`
/// where the mint withholds.
fn coin_with(bench: &mut Bench, pool: &PoolState, extensions: &[(u16, Vec<u8>)]) {
    let mut mint = bench.account(&pool.base_mint).unwrap();
    let mut d = mint.data[..82].to_vec();
    if !extensions.is_empty() {
        d.resize(165, 0);
        d.push(1);
        for (kind, value) in extensions {
            tlv(&mut d, *kind, value);
        }
    }
    mint.data = d;
    mint.lamports = 10_000_000_000;
    bench.svm.set_account(pool.base_mint, mint).unwrap();
    let mut vault = bench.account(&pool.base_vault).unwrap();
    let mut d = vault.data[..165].to_vec();
    d.push(2);
    tlv(&mut d, 7, &[]);
    if extensions
        .iter()
        .any(|(kind, _)| *kind == TRANSFER_FEE_CONFIG)
    {
        tlv(&mut d, 2, &[0; 8]);
    }
    vault.data = d;
    vault.lamports = 10_000_000_000;
    bench.svm.set_account(pool.base_vault, vault).unwrap();
}

/// **A Pro pool's coin that withholds a part of each transfer is priced
/// through what it withholds**: `pro_buy` and `pro_sell` take nothing
/// back. On the recorded Pro pool, its coin written with a transfer fee,
/// each way over four amounts, the program pays the module's quote to the
/// atom and refuses an atom more: a buy is paid what the vault sends less
/// what its transfer withholds, a sale is priced on what reaches the
/// vault. The fees: 3 % with no maximum, the authority that may take it
/// back the pool's config or another (on a Pro pool the program takes
/// back neither), 1 % up to 5,000 atoms, and 2 % with 7 % from the
/// bench's epoch or from the next.
#[test]
fn a_pro_pools_coin_that_withholds_is_priced_through_what_it_withholds() {
    let (mut swaps, mut unquoted) = (0, 0);
    for (name, case, fresh) in recorded(PRO) {
        let pool = state(&fresh, &pool_of(&case));
        let epoch = fresh.clock().epoch;
        let all = (0, u64::MAX, 300);
        for (what, authority, older, newer) in [
            ("3 %", pool.config, all, all),
            ("3 %, another authority", WRAPPED_SOL_MINT, all, all),
            (
                "1 % up to 5,000",
                pool.config,
                (0, 5_000, 100),
                (0, 5_000, 100),
            ),
            (
                "2 %, 7 % from this epoch",
                pool.config,
                (0, u64::MAX, 200),
                (epoch, u64::MAX, 700),
            ),
            (
                "2 %, 7 % from the next",
                pool.config,
                (0, u64::MAX, 200),
                (epoch + 1, u64::MAX, 700),
            ),
        ] {
            let mut bench = fresh.clone();
            let fee = fee_config(&authority, older, newer);
            coin_with(&mut bench, &pool, &[(TRANSFER_FEE_CONFIG, fee)]);
            let opened = open(&bench, &case);
            for (input, amounts) in ways(&*opened) {
                for &amount in &amounts[1..5] {
                    let at = Walk::WIDEST;
                    if quote(&bench, &*opened, &input, amount, Mode::ExactIn, at).is_err() {
                        unquoted += 1;
                        continue;
                    }
                    let mut b = bench.clone();
                    held(&format!("{name}: {what}"), &case, &mut b, &input, amount);
                    swaps += 1;
                }
            }
        }
    }
    assert_eq!((swaps, unquoted), (35, 5));
}

/// **A coin whose extensions hide its transfer fee from the program is
/// declined.** The program reads a coin's mint with a reader that knows
/// the extensions up to `ConfidentialMintBurn` (24) and stops at a later
/// one: where `ScaledUiAmount` (25) or `Pausable` (26) comes before the
/// coin's `TransferFeeConfig` (3 %), it reads no fee and swaps as for a
/// coin that withholds nothing, while the token program withholds. On the
/// standard pool its buy of a SOL is paid less than the quote of the
/// same coin with the extension after the fee, nothing taken back; on the
/// Pro pool its sale of 10¹⁴ is priced on the whole of what was given;
/// the other two ways pay what that quote pays. The module prices none of
/// them (`unsupported`). Written after the fee, the extension moves
/// nothing: the program pays the module's quote, each way.
#[test]
fn a_coin_whose_extensions_hide_its_transfer_fee_from_the_program_is_declined() {
    let (mut held_after, mut ran_before, mut paid_otherwise) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        if name != "heaven-sol" && name != PRO {
            continue;
        }
        let pool = state(&fresh, &pool_of(&case));
        let fee = (
            TRANSFER_FEE_CONFIG,
            fee_config(&pool.config, (0, u64::MAX, 300), (0, u64::MAX, 300)),
        );
        let mut scaled = vec![0u8; 56];
        scaled[32..40].copy_from_slice(&1.0f64.to_le_bytes());
        scaled[48..56].copy_from_slice(&1.0f64.to_le_bytes());
        for (kind, value) in [(25u16, scaled), (26, [[3u8; 32].as_slice(), &[0]].concat())] {
            let mut after = fresh.clone();
            coin_with(&mut after, &pool, &[fee.clone(), (kind, value.clone())]);
            let mut before = fresh.clone();
            coin_with(&mut before, &pool, &[(kind, value), fee.clone()]);
            for (input, amount) in [
                (WRAPPED_SOL_MINT, 1_000_000_000),
                (pool.base_mint, 100_000_000_000_000),
            ] {
                let what = format!("{name}: {amount} of {input}, extension {kind}");
                let mut b = after.clone();
                held(&what, &case, &mut b, &input, amount);
                held_after += 1;
                let hidden = open(&before, &case);
                assert!(
                    matches!(
                        quote(
                            &before,
                            &*hidden,
                            &input,
                            amount,
                            Mode::ExactIn,
                            Walk::WIDEST
                        ),
                        Err(Refusal::Unsupported(_))
                    ),
                    "{what}: priced"
                );
                let shown = open(&after, &case);
                let quoted = quote(&after, &*shown, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .unwrap()
                    .amount;
                let req = request(&after, &*shown, &input, amount, 1, Mode::ExactIn);
                let leg = shown.leg(&req, &after.chain(), &after.clock()).unwrap();
                let mut sent = before.clone();
                let side = shown.pair().side(&input).unwrap();
                let trader = sent.trader;
                sent.fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
                let outcome = sent.run(&leg).unwrap_or_else(|why| panic!("{what}: {why}"));
                ran_before += 1;
                let received = outcome.token_delta(&leg.destination);
                paid_otherwise += u32::from(received != i128::from(quoted));
            }
        }
    }
    assert_eq!((held_after, ran_before, paid_otherwise), (8, 8, 4));
}

/// Where a pool says the side its fees are taken on, and whose groups of
/// fees it is charged.
const FEE_SIDE_AT: usize = 937;
const FEE_GROUPS_AT: usize = 941;

/// The fees of a pool and of its config written apart, each group of
/// each with a first tier at a cap of nothing and a second past it: the
/// pool's own 1 and 2 bps in group 0, 4 in group 1, 8 in group 4; the
/// config's 16 and 32, 64, 128. Whose groups, and which tier, a fee is
/// charged at reads off its rate.
fn fees_apart(bench: &mut Bench, key: &Address, config: &Address) {
    for (g, own, theirs) in [
        (0, (1, 2), (16, 32)),
        (1, (4, 4), (64, 64)),
        (4, (8, 8), (128, 128)),
    ] {
        for (account, base, (first, past)) in [(*key, 96, own), (*config, 88, theirs)] {
            let at = base + 72 * g;
            write(bench, &account, at, &tier(0, first, first));
            write(bench, &account, at + 16, &tier(u64::MAX, past, past));
            write(bench, &account, at + 64, &2u64.to_le_bytes());
        }
    }
}

/// **A pool's fees are taken on the side and from the groups its bytes
/// say.** Byte 937 says the side: 2, on every recorded pool, SOL; 1 the
/// coin. Byte 941 says whose groups, whatever the pool's kind: 1, on the
/// recorded Pro pool, the pool's own; 0, on the recorded standard pools,
/// its config's. On every pool, its own fees and its config's written
/// apart ([`fees_apart`]), each of the four ways of the two bytes, each
/// way over three amounts, the program pays the module's quote to the
/// atom, and the fee the quote states is what the reserves leave. In the
/// coin, a buy's fee comes off what its curve gives and stays in the
/// vault, a sale's off what reached the vault before its curve, each
/// group at its first tier whatever the market cap, and the program's
/// event states none of it. On the Pro pool with its coin written to
/// withhold 3 %, the same in the coin, from either groups.
///
/// The bytes' other values the program reads as 2 and as 0 (937 at 0 and
/// 3, 941 at 2): the module declines them (`unsupported`), and the leg
/// built where they are 2 and 0 is paid the same there.
#[test]
fn a_pools_fees_are_taken_on_the_side_and_from_the_groups_its_bytes_say() {
    let (mut swaps, mut unquoted, mut declined) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = state(&fresh, &key);
        let mut apart = fresh.clone();
        fees_apart(&mut apart, &key, &pool.config);
        let mut withholding = apart.clone();
        let fee = fee_config(&pool.config, (0, u64::MAX, 300), (0, u64::MAX, 300));
        coin_with(&mut withholding, &pool, &[(TRANSFER_FEE_CONFIG, fee)]);
        let mut states = vec![];
        for side in [2u8, 1] {
            for groups in [0u8, 1] {
                states.push((format!("937 {side}, 941 {groups}"), &apart, side, groups));
            }
        }
        if name == PRO {
            for groups in [0u8, 1] {
                states.push((format!("3 %, 937 1, 941 {groups}"), &withholding, 1, groups));
            }
        }
        for (what, bench, side, groups) in states {
            let mut bench = bench.clone();
            write(&mut bench, &key, FEE_SIDE_AT, &[side]);
            write(&mut bench, &key, FEE_GROUPS_AT, &[groups]);
            let opened = open(&bench, &case);
            for (input, amounts) in ways(&*opened) {
                for &amount in &amounts[2..5] {
                    let quoted = quote(
                        &bench,
                        &*opened,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    );
                    let Ok(quoted) = quoted else {
                        unquoted += 1;
                        continue;
                    };
                    let coin = if side == 1 {
                        pool.base_mint
                    } else {
                        WRAPPED_SOL_MINT
                    };
                    assert_eq!(quoted.fee_mint, coin, "{name}: {what}");
                    let mut b = bench.clone();
                    held(&format!("{name}: {what}"), &case, &mut b, &input, amount);
                    swaps += 1;
                }
            }
        }
        for (at, value, as_read) in [
            (FEE_SIDE_AT, 0u8, 2u8),
            (FEE_SIDE_AT, 3, 2),
            (FEE_GROUPS_AT, 2, 0),
        ] {
            let mut read = apart.clone();
            write(&mut read, &key, at, &[as_read]);
            let mut written = apart.clone();
            write(&mut written, &key, at, &[value]);
            let what = format!("{name}: {at} at {value}");
            let refused = MODULE.open(&Candidate::account(key), &written.chain());
            assert!(matches!(refused, Err(Refusal::Unsupported(_))), "{what}");
            let opened = open(&read, &case);
            for (input, amounts) in ways(&*opened) {
                let amount = amounts[3];
                let Ok(quoted) =
                    quote(&read, &*opened, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let req = request(
                    &read,
                    &*opened,
                    &input,
                    amount,
                    quoted.amount,
                    Mode::ExactIn,
                );
                let ran = swap(&mut written.clone(), &*opened, &req)
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(quoted.amount),
                    "{what}"
                );
                declined += 1;
            }
        }
    }
    assert_eq!((swaps, unquoted, declined), (132, 0, 30));
}

/// Every group of a pool's own fees and of its config's at four tiers, the
/// last one charged: the most a swap reads of them.
fn four_tiers(bench: &mut Bench, key: &Address, config: &Address) {
    for g in 0..5u32 {
        for (account, base) in [(*key, 96), (*config, 88)] {
            let at = base + 72 * g as usize;
            write(bench, &account, at, &tier(1, 1, 1));
            write(bench, &account, at + 16, &tier(2, 2, 2));
            write(bench, &account, at + 32, &tier(3, 3, 3));
            write(bench, &account, at + 48, &tier(u64::MAX, 20 + g, 30 + g));
            write(bench, &account, at + 64, &4u64.to_le_bytes());
        }
    }
}

/// A token metadata of `uri` bytes of address.
fn metadata(mint: &Address, uri: usize) -> Vec<u8> {
    let mut value = [[5u8; 32], mint.to_bytes()].concat();
    for len in [32, 10, uri] {
        value.extend_from_slice(&u32::try_from(len).unwrap().to_le_bytes());
        value.extend(std::iter::repeat_n(b'x', len));
    }
    value.extend_from_slice(&0u32.to_le_bytes());
    value
}

/// Extensions of a mint or a token account: each its type and its value.
type Extensions = Vec<(u16, Vec<u8>)>;

/// **The extensions a coin's mint is written with** where its compute is
/// proved, each a value of its type's length, none that stops a transfer
/// (a transfer hook with no program, nothing paused): fourteen the
/// program's reader of a mint knows, and two it does not, written after
/// the coin's transfer fee.
fn extensions_of(mint: &Address) -> (Extensions, Extensions) {
    let other = |n: u8| [n; 32].to_vec();
    let with_mint = [[5u8; 32], mint.to_bytes()].concat();
    let mut interest = vec![0u8; 52];
    interest[..32].copy_from_slice(&[9; 32]);
    let member = [mint.to_bytes(), [4; 32]].concat();
    let member = [member, 1u64.to_le_bytes().to_vec()].concat();
    let group = [
        [5u8; 32].as_slice(),
        mint.as_ref(),
        &1u64.to_le_bytes(),
        &9u64.to_le_bytes(),
    ]
    .concat();
    let known = vec![
        (3, other(7)),
        (4, vec![0; 65]),
        (6, vec![1]),
        (10, interest),
        (12, other(8)),
        (14, vec![0; 64]),
        (16, vec![0; 129]),
        (18, with_mint.clone()),
        (19, metadata(mint, 200)),
        (20, with_mint.clone()),
        (21, group),
        (22, with_mint),
        (23, member),
        (24, vec![0; 64]),
    ];
    let mut scaled = vec![0u8; 56];
    scaled[32..40].copy_from_slice(&1.0f64.to_le_bytes());
    scaled[48..56].copy_from_slice(&1.0f64.to_le_bytes());
    let late = vec![(25, scaled), (26, [other(3), vec![0]].concat())];
    (known, late)
}

/// The extensions a wallet can give its own token account of a coin,
/// each off: a memo required, a CPI guard, confidential transfers (which
/// still take others), a confidential fee, a transfer hook's, a pause's.
fn account_extensions() -> Extensions {
    let mut confidential = vec![0u8; 295];
    confidential[0] = 1;
    confidential[261] = 1;
    confidential[262] = 1;
    vec![
        (8, vec![0]),
        (11, vec![0]),
        (5, confidential),
        (17, vec![0; 64]),
        (15, vec![0]),
        (27, vec![]),
    ]
}

/// The bench's trader's token account of `pool`'s coin, made by the
/// associated token program and given `extensions` more.
fn coin_account_with(bench: &mut Bench, pool: &PoolState, extensions: &[(u16, Vec<u8>)]) {
    let trader = bench.trader;
    let at = bench
        .fund(&trader, &pool.base_mint, &pool.base_token_program, 0)
        .unwrap();
    let mut account = bench.account(&at).unwrap();
    for (kind, value) in extensions {
        tlv(&mut account.data, *kind, value);
    }
    account.lamports = 1_000_000_000;
    bench.svm.set_account(at, account).unwrap();
}

/// The amounts a part of compute is held on: the ladders, and two buys
/// more of 5·10¹² and 5·10¹³ lamports.
fn compute_ladder(pool: &dyn Pool) -> Vec<(Address, u64)> {
    let mut amounts = Vec::new();
    for (input, ladder) in ways(pool) {
        amounts.extend(ladder.iter().map(|&amount| (input, amount)));
    }
    let sol = pool.pair().quote.mint;
    amounts.extend([(sol, 5_000_000_000_000), (sol, 50_000_000_000_000)]);
    amounts
}

/// **What each swap of the ladder burns, and what its leg declares**, on
/// `bench`, by its input and amount: each held to its quote ([`held`]),
/// none where the module has no quote.
fn burns(name: &str, case: &Case, bench: &Bench) -> Vec<((Address, u64), (u64, u32))> {
    let pool = open(bench, case);
    compute_ladder(&*pool)
        .into_iter()
        .filter(|(input, amount)| {
            quote(bench, &*pool, input, *amount, Mode::ExactIn, Walk::WIDEST).is_ok()
        })
        .map(|(input, amount)| {
            let mut b = bench.clone();
            let done = held_leg(name, case, &mut b, &input, amount);
            ((input, amount), (done.units, done.declared))
        })
        .collect()
}

/// **What the same swaps burn more on `with` than on `without`, and what
/// their legs declare more**, at the most over them: the leg's part is
/// held where it declares no less more on any one of them.
fn burnt_more(name: &str, case: &Case, [with, without]: [&Bench; 2]) -> (i64, i64) {
    let before = burns(name, case, without);
    let mut most = (i64::MIN, 0);
    for (swap, (units, declared)) in burns(name, case, with) {
        let Some((_, (less, declared_less))) = before.iter().find(|(s, _)| *s == swap) else {
            continue;
        };
        let more = (
            units as i64 - *less as i64,
            i64::from(declared) - i64::from(*declared_less),
        );
        assert!(
            more.1 >= more.0,
            "{name} {swap:?}: burnt {} more, declared {}",
            more.0,
            more.1
        );
        most = most.max(more);
    }
    most
}

/// **Each part of what a leg declares covers what the program burns for
/// it**, held by pairs of states that differ in that part alone, the same
/// swaps run on both and held to their quotes, each way over the ladders
/// and two buys more (5·10¹² and 5·10¹³ lamports): the leg declares no
/// less more on the one than the program burns more. On the deep pool, on
/// `heaven-sol` (the two standard configs) and on the Pro pool, every
/// group of the pool's own fees and of its config's at four tiers, the
/// last one charged:
///
/// - **the swap**: the coin a mint of Token-2022 with no extension, on
///   either side of the fees and from either groups (on every pool): the
///   most the program burnt, and the leg declares a tenth over it;
/// - **a mint with extensions**: one, of each of sixteen types, against
///   none;
/// - **an extension**: one more, of each type, in front of a transfer fee
///   of 3 %, and in front of every other known type and the fee (the two
///   types the program's reader does not know, after the fee);
/// - **a transfer fee**: of 3 %, against none;
/// - **the mint's length**: a token metadata 30,000 bytes longer, beside
///   the transfer fee;
/// - **the trader's token account of the coin**: one extension more, of
///   each of six, each off, beside the transfer fee.
///
/// What the program burnt more is pinned at the most: each part is the
/// most of its pairs. And the state of the most extensions: the Pro pool,
/// its coin with fifteen and the trader's account with three more, burns
/// under what its leg declares.
#[test]
fn each_part_of_a_leg_covers_what_the_program_burns_for_it() {
    let mut most: std::collections::BTreeMap<(&str, u8), (i64, i64)> = Default::default();
    let mut swaps = 0;
    let mut hold = |part: &'static str, kind: u8, (burnt, declared): (i64, i64)| {
        let at = most.entry((part, kind)).or_insert((i64::MIN, 0));
        *at = (*at).max((burnt, declared));
    };
    let mut base: std::collections::BTreeMap<(u8, bool), (u64, u32)> = Default::default();
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = state(&fresh, &key);
        let kind = pool.kind;
        let mut tiers = fresh.clone();
        four_tiers(&mut tiers, &key, &pool.config);
        // The swap, on every pool: either side, either groups.
        for (side, groups) in [(2u8, 0u8), (2, 1), (1, 0), (1, 1)] {
            let mut bare = tiers.clone();
            write(&mut bare, &key, FEE_SIDE_AT, &[side]);
            write(&mut bare, &key, FEE_GROUPS_AT, &[groups]);
            coin_with(&mut bare, &pool, &[]);
            for ((input, _), (units, declared)) in burns(&name, &case, &bare) {
                let at = base
                    .entry((kind, input == WRAPPED_SOL_MINT))
                    .or_insert((0, 0));
                *at = (at.0.max(units), declared);
                swaps += 1;
            }
        }
        if name == "heaven-thin" || name == "heaven-second-config" {
            continue;
        }
        let at = |extensions: &[(u16, Vec<u8>)]| {
            let mut b = tiers.clone();
            coin_with(&mut b, &pool, extensions);
            b
        };
        let (known, late) = extensions_of(&pool.base_mint);
        let fee = (
            TRANSFER_FEE_CONFIG,
            fee_config(&pool.config, (0, u64::MAX, 300), (0, u64::MAX, 300)),
        );
        let bare = at(&[]);
        let withholding = at(std::slice::from_ref(&fee));
        for extension in known.iter().chain(&late) {
            hold(
                "a mint with extensions",
                kind,
                burnt_more(&name, &case, [&at(std::slice::from_ref(extension)), &bare]),
            );
        }
        for extension in &known {
            let front = [extension.clone(), fee.clone()];
            hold(
                "an extension",
                kind,
                burnt_more(&name, &case, [&at(&front), &withholding]),
            );
            let others: Vec<_> = known
                .iter()
                .filter(|e| e.0 != extension.0)
                .cloned()
                .collect();
            let without = [others.clone(), vec![fee.clone()]].concat();
            let with = [vec![extension.clone()], without.clone()].concat();
            hold(
                "an extension",
                kind,
                burnt_more(&name, &case, [&at(&with), &at(&without)]),
            );
        }
        for extension in &late {
            let with = [fee.clone(), extension.clone()];
            hold(
                "an extension",
                kind,
                burnt_more(&name, &case, [&at(&with), &withholding]),
            );
        }
        hold(
            "a transfer fee",
            kind,
            burnt_more(&name, &case, [&withholding, &bare]),
        );
        let long = [(19, metadata(&pool.base_mint, 30_000)), fee.clone()];
        let short = [(19, metadata(&pool.base_mint, 0)), fee.clone()];
        hold(
            "the mint's length",
            kind,
            burnt_more(&name, &case, [&at(&long), &at(&short)]),
        );
        for extension in account_extensions() {
            let mut with = withholding.clone();
            coin_account_with(&mut with, &pool, &[extension]);
            let mut without = withholding.clone();
            coin_account_with(&mut without, &pool, &[]);
            hold(
                "an extension of the trader's account",
                kind,
                burnt_more(&name, &case, [&with, &without]),
            );
        }
        if name == PRO {
            let mut most_of_all = at(&[known.clone(), vec![fee.clone()], late.clone()].concat());
            coin_account_with(&mut most_of_all, &pool, &account_extensions()[..3]);
            let worst = burns(&name, &case, &most_of_all);
            let buy = (WRAPPED_SOL_MINT, 50_000_000_000_000);
            let (_, burnt) = worst.iter().find(|(swap, _)| *swap == buy).unwrap();
            assert_eq!(*burnt, (46_085, 53_465), "the most extensions");
        }
    }
    // The swap: the most burnt each way, and declared a tenth over it.
    let swap: Vec<_> = base
        .iter()
        .map(|(&(kind, buy), &(units, declared))| {
            assert!(u64::from(declared) * 10 >= units * 11, "{kind} {buy}");
            (kind, buy, units, declared)
        })
        .collect();
    assert_eq!(
        swap,
        [
            (1, false, 39_154, 43_070),
            (1, true, 39_639, 43_603),
            (2, false, 39_183, 43_102),
            (2, true, 44_455, 48_901),
        ]
    );
    let parts: Vec<_> = most
        .iter()
        .map(|(&(part, kind), &(burnt, _))| (part, kind, burnt))
        .collect();
    assert_eq!(
        parts,
        [
            ("a mint with extensions", 1, 1_506),
            ("a mint with extensions", 2, 1_506),
            ("a transfer fee", 1, 2_744),
            ("a transfer fee", 2, 9_406),
            ("an extension", 1, 418),
            ("an extension", 2, 526),
            ("an extension of the trader's account", 1, 140),
            ("an extension of the trader's account", 2, 140),
            ("the mint's length", 1, 120),
            ("the mint's length", 2, 240),
        ]
    );
    assert_eq!(swaps, 260);
}

/// **A coin's standard pool is found from the coin alone**: on every
/// recorded standard pool, the module derives the pool's address from its
/// coin's mint, and opens it from there. A Pro pool is elsewhere.
#[test]
fn a_coins_standard_pool_is_derived_from_the_coin() {
    let mut derived = 0;
    for (name, case, bench) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = state(&bench, &key);
        let candidates = MODULE.derive(&pool.base_mint);
        assert_eq!(candidates.len(), 1, "{name}");
        let found = candidates[0].pool == key;
        assert_eq!(found, name != PRO, "{name}");
        if found {
            let opened = MODULE.open(&candidates[0], &bench.chain()).unwrap();
            assert_eq!(opened.key(), key);
            derived += 1;
        }
        assert_eq!(MODULE.derive(&WRAPPED_SOL_MINT), []);
    }
    assert_eq!(derived, 4);
}

/// **The pool opened again is the pool opened**: after a swap, the pool
/// the module reopens from its account is the one the venue opens, and
/// quotes what it quotes.
#[test]
fn a_pool_opened_again_after_a_swap_is_the_pool_opened() {
    let mut reopened = 0;
    for (name, case, fresh) in recorded(CASES) {
        let mut bench = fresh.clone();
        held(&name, &case, &mut bench, &WRAPPED_SOL_MINT, BUYS[3]);
        let first = open(&fresh, &case);
        let again = first.reopen(&bench.chain()).unwrap().unwrap();
        let opened = open(&bench, &case);
        for (input, amounts) in ways(&*opened) {
            assert_eq!(
                quote(
                    &bench,
                    &*again,
                    &input,
                    amounts[3],
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                quote(
                    &bench,
                    &*opened,
                    &input,
                    amounts[3],
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                "{name}"
            );
        }
        assert!(HeavenPool::at(pool_of(&case), &bench.chain()).is_ok());
        reopened += 1;
    }
    assert_eq!(reopened, 5);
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
    assert_eq!(images, 25, "images held to the chain's");
    for build in info.proved {
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
    assert_eq!((info.proved.len(), cases_ran.len()), (2, 2));
}
