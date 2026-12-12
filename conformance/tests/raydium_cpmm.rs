//! **The Raydium CPMM module against the Raydium CPMM program.**
//!
//! Every recorded pool (wrapped SOL against a coin and against a stable
//! coin, on fifteen of the program's configs; with a creator's fee taken
//! in token 0, in token 1 and in whichever goes in, and with none; with a
//! mint under Token-2022 on one side and on both, plain, withholding a
//! part of every transfer, and carrying the extensions that can stop one;
//! deep, thin, of a hundred atoms a side, of one atom on a side, and owing
//! nearly all its vaults hold) is opened by the module from the bench's
//! accounts. The module quotes, builds, and the program runs what it built
//! with a slippage of zero: a quote one atom above what the program pays
//! reverts, one atom below fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    burns_what_is_declared, creations, holds, is_the_venues, lamports_beyond,
    moves_what_the_leg_says, names, one_atom_short, quote, recorded, request, swap, swap_alone,
    trades_by_its_bytes, unaccounted, venue_refuses, with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    check, Address, Candidate, Clock, LegReq, Mode, Pool, Query, Refusal, Role, Venue, Walk,
};
use dad_venue_raydium_cpmm::accounts::{AmmConfig, PoolState};
use dad_venue_raydium_cpmm::price::{self, Swap};
use dad_venue_raydium_cpmm::{program, CpmmPool, MODULE};

const CASES: &str = "raydium-cpmm-";

/// The program's own errors, by their numbers and the names its source
/// gives them. A swap past its limit: an output under its minimum, or an
/// input over its maximum (`ExceededSlippage`).
const EXCEEDED_SLIPPAGE: u32 = 6_005;
/// A pool whose swaps are disabled, or that is not open yet
/// (`NotApproved`).
const NOT_APPROVED: u32 = 6_000;
/// A curve with no answer: fees past the input, rates of nothing where
/// the program divides by them (`ZeroTradingTokens`).
const ZERO_TRADING_TOKENS: u32 = 6_006;
/// The fees a pool owes, added past an amount (`MathOverflow`).
const MATH_OVERFLOW: u32 = 6_011;
/// A pool that owes more out of a vault than the vault holds
/// (`InsufficientVault`).
const INSUFFICIENT_VAULT: u32 = 6_012;
/// A side of the creator's fee the program does not have
/// (`InvalidFeeModel`).
const INVALID_FEE_MODEL: u32 = 6_013;
/// The framework's errors the program refuses with, by their numbers: an
/// amount that must be more than nothing and is not (a swap that pays
/// nothing, or of which nothing arrives), an account named read-only that
/// it writes, an account that is not the one the pool names, an account
/// with another first eight bytes, one that does not read, one of another
/// program.
const NOT_MORE_THAN_NOTHING: u32 = 2_505;
const NOT_WRITABLE: u32 = 2_000;
const NOT_THE_ADDRESS: u32 = 2_012;
const NOT_THE_SEEDS: u32 = 2_006;
const WRITABLE_TWICE: u32 = 2_040;
const OTHER_DISCRIMINATOR: u32 = 3_002;
const DOES_NOT_READ: u32 = 3_003;
const OTHER_OWNER: u32 = 3_007;
/// The token programs' own errors: an account that is frozen, a mint
/// that is not the account's, an owner that is not the signer.
const TOKEN_FROZEN: u32 = 17;
const TOKEN_MINT_MISMATCH: u32 = 3;
const TOKEN_OWNER_MISMATCH: u32 = 4;

/// The pool that holds one atom of one of its tokens to price on: no
/// swap is paid that atom.
const ONE_ATOM: &str = "raydium-cpmm-one-atom";

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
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
    10_000_000_000_000,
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

/// The balance of a token account of the bench.
fn balance(bench: &Bench, key: &Address) -> u64 {
    dad_token::account::balance(&bench.chain(), key).unwrap()
}

/// **What the program says of a swap**, read from the event it logs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Event {
    pool: Address,
    /// The two reserves the swap was priced on.
    input_vault_before: u64,
    output_vault_before: u64,
    /// What the input vault received, and what the output vault sent.
    input_amount: u64,
    output_amount: u64,
    /// What each mint withheld of its transfer.
    input_transfer_fee: u64,
    output_transfer_fee: u64,
    base_input: bool,
    input_mint: Address,
    output_mint: Address,
    trade_fee: u64,
    creator_fee: u64,
    creator_fee_on_input: bool,
}

fn event(logs: &[String]) -> Event {
    let mut events = logs
        .iter()
        .filter_map(|line| line.strip_prefix("Program data: "))
        .filter_map(dad_conformance::rpc::unbase64)
        .filter(|data| data.len() > 8 && data[..8] == program::SWAP_EVENT);
    let data = events.next().expect("no event of a swap in the logs");
    assert!(events.next().is_none(), "two swaps in one transaction");
    assert_eq!(data.len(), 170, "the event's length");
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    let key = |at: usize| Address::new_from_array(data[at..at + 32].try_into().unwrap());
    let flag = |at: usize| match data[at] {
        0 => false,
        1 => true,
        other => panic!("a flag of {other}"),
    };
    Event {
        pool: key(8),
        input_vault_before: word(40),
        output_vault_before: word(48),
        input_amount: word(56),
        output_amount: word(64),
        input_transfer_fee: word(72),
        output_transfer_fee: word(80),
        base_input: flag(88),
        input_mint: key(89),
        output_mint: key(121),
        trade_fee: word(153),
        creator_fee: word(161),
        creator_fee_on_input: flag(169),
    }
}

/// Writes `bytes` into an account of the bench at `at`.
fn write(bench: &mut Bench, key: &Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
}

/// Cuts or grows an account of the bench to `len` bytes, with lamports
/// for the rent of any length a proof writes.
fn resize(bench: &mut Bench, key: &Address, len: usize) {
    let mut account = bench.account(key).unwrap();
    account.data.resize(len, 0);
    account.lamports = account.lamports.max(1_000_000_000);
    bench.svm.set_account(*key, account).unwrap();
}

/// Sets the bench's clock to `unix_timestamp`.
fn set_time(bench: &mut Bench, unix_timestamp: i64) {
    let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
    clock.unix_timestamp = unix_timestamp;
    bench.svm.set_sysvar(&clock);
}

/// Sets the bench's clock to `epoch`.
fn set_epoch(bench: &mut Bench, epoch: u64) {
    let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
    clock.epoch = epoch;
    bench.svm.set_sysvar(&clock);
}

/// The case's pool as its own type, from the bench as it is now.
fn typed(bench: &Bench, case: &Case) -> CpmmPool {
    CpmmPool::at(pool_of(case), &bench.chain()).unwrap()
}

/// What a swap on the recorded pool is declared at: a pool opened from
/// its account read its mints, and has the number.
fn declared(bench: &Bench, case: &Case) -> u32 {
    typed(bench, case)
        .compute_units()
        .expect("a pool opened from its account read its mints")
}

fn query<'a>(
    chain: &'a dad_conformance::Chain<'a>,
    clock: &'a Clock,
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

/// **Every point a swap is held to** ([`holds`]), and whether its
/// transaction burnt within the limit `dad-tx` declares for it. A leg
/// here declares what its swap burns and no room beside it, and the
/// bench's transaction carries, for each token account of the leg, an
/// instruction that creates it if it is missing, which burns also where
/// the account is there, and which `dad-tx` counts by what it meets.
/// Where the transaction burns past its limit all the same, such a swap
/// is held to every point but that one, is said so here, and is counted
/// by the proof that ran it.
fn held_to(
    what: &str,
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    req: &LegReq,
    ran: &Ran,
    amounts: (u64, u64),
) -> bool {
    if holds(bench, case, pool, req, ran, amounts).is_ok() {
        return true;
    }
    moves_what_the_leg_says(bench, case, pool, req, ran, amounts)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let why = burns_what_is_declared(pool, req, ran)
        .expect_err("held to all but the compute, and the compute holds");
    assert!(
        why.starts_with("burnt ") && u64::from(ran.leg.compute_units) >= ran.leg_units(),
        "{what}: {why}"
    );
    false
}

/// What a swap did, held to its quote and to what every swap is held to.
#[derive(Debug, Clone, Copy)]
struct Done {
    received: u64,
    paid: u64,
    /// What the leg's swap burnt, and what the leg declared for it.
    units: u64,
    declared: u32,
    /// The swap as the module priced it whole, and as the program's event
    /// says it.
    priced: Swap,
    event: Event,
    /// Whether the transaction, with the creations of the leg's token
    /// accounts beside the swap, burnt within the limit `dad-tx` declares
    /// for it. Where it did not, the swap is held to every point but that
    /// one.
    within_the_limit: bool,
}

/// **A swap at zero slippage, held to the module's quote**: with the
/// input pinned the destination receives the quote to the atom and the
/// source loses the amount; with the output pinned the destination
/// receives the amount and the source loses the quote. The limit the leg
/// wrote is the request's; the program's own event states the reserves
/// the module priced on, what the two vaults took and sent, what each
/// mint withheld, the trade fee and the creator's fee with its side, as
/// the module states them; the pool's account counts the fees the module
/// says the swap owes, each where it says; no swap burns more than its
/// leg declares; and everything a swap is held to holds, the limit of
/// its transaction included.
fn held(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Done {
    let done = held_counted(name, case, bench, input, amount, mode);
    assert!(
        done.within_the_limit,
        "{name}: {amount} of {input}, {mode:?}: past the limit of its transaction"
    );
    done
}

/// [`held`], for a proof that counts the swaps whose transactions burnt
/// past their limit ([`held_to`]) instead of refusing them.
fn held_counted(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Done {
    let pool = open(bench, case);
    held_on(name, case, bench, &*pool, input, amount, mode, false)
}

/// [`held_counted`] on `pool`, a pool the caller opened; `alone` sends
/// the leg with nothing beside it, where the wallet's token accounts are
/// there already.
#[allow(clippy::too_many_arguments)]
fn held_on(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
    alone: bool,
) -> Done {
    let key = pool.key();
    let pair = pool.pair();
    let zero_for_one = *input == pair.base.mint;
    let what = format!("{name}: {amount} of {input}, {mode:?}");
    let quoted = quote(bench, pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    assert_eq!(quoted.fee_mint, *input, "{what}");
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let typed = CpmmPool::at(key, &bench.chain()).unwrap();
    let priced = typed
        .swap(&Query {
            accounts: &bench.chain(),
            clock: &bench.clock(),
            input: *input,
            amount,
            mode,
            walk: Walk::WIDEST,
        })
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let req = request(bench, pool, input, amount_in, amount_out, mode);
    one_atom_short(bench, pool, &req, EXCEEDED_SLIPPAGE)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let tracked = typed.tracked_reserves(&bench.chain()).unwrap();
    let before = state(bench, &key);
    let sent = if alone {
        swap_alone(bench, pool, &req)
    } else {
        swap(bench, pool, &req)
    };
    let ran = sent
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    let within_the_limit = held_to(
        &what,
        bench,
        case,
        pool,
        &req,
        &ran,
        (amount_in, amount_out),
    );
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
    // What the leg declares its swap takes of the payer is what it took,
    // to the lamport, beyond the fee, the swap's own amounts and the token
    // accounts the transaction created: nothing.
    assert_eq!(
        lamports_beyond(bench, pool, &req, &ran, (amount_in, amount_out)),
        i128::from(ran.leg.payer_rent),
        "{what}: what the swap took of the payer"
    );
    // What the leg declares is at least what its swap burnt.
    let units = ran.leg_units();
    assert!(
        u64::from(ran.leg.compute_units) >= units,
        "{what}: burnt {units} of the {} declared",
        ran.leg.compute_units
    );
    // The program's own word for the swap.
    let said = event(&ran.outcome.logs);
    let (reserve_in, reserve_out) = if zero_for_one {
        (tracked.token_0, tracked.token_1)
    } else {
        (tracked.token_1, tracked.token_0)
    };
    assert_eq!(
        said,
        Event {
            pool: key,
            input_vault_before: reserve_in,
            output_vault_before: reserve_out,
            input_amount: priced.input,
            output_amount: priced.output,
            input_transfer_fee: amount_in - priced.input,
            output_transfer_fee: priced.output - amount_out,
            base_input: mode == Mode::ExactIn,
            input_mint: *input,
            output_mint: pair.other(input).unwrap().mint,
            trade_fee: priced.trade_fee,
            creator_fee: priced.creator_fee,
            creator_fee_on_input: priced.creator_on_input,
        },
        "{what}: the program's event"
    );
    // The fee the quote states is what the program took from the input,
    // in its own word: the trade fee, and the creator's where it took it
    // there.
    let taken_from_input = if said.creator_fee_on_input {
        said.trade_fee + said.creator_fee
    } else {
        said.trade_fee
    };
    assert_eq!(quoted.fee_amount, taken_from_input, "{what}: the fee");
    // The pool the swap leaves: the fees it owes more, each where the
    // module says, and the reserves the next swap is priced on.
    let after = state(bench, &key);
    let mut expected = before;
    {
        let (protocol, fund, creator_in, creator_out) = if zero_for_one {
            (
                &mut expected.protocol_fees_token_0,
                &mut expected.fund_fees_token_0,
                &mut expected.creator_fees_token_0,
                &mut expected.creator_fees_token_1,
            )
        } else {
            (
                &mut expected.protocol_fees_token_1,
                &mut expected.fund_fees_token_1,
                &mut expected.creator_fees_token_1,
                &mut expected.creator_fees_token_0,
            )
        };
        *protocol += priced.protocol_fee;
        *fund += priced.fund_fee;
        if priced.creator_on_input {
            *creator_in += priced.creator_fee;
        } else {
            *creator_out += priced.creator_fee;
        }
    }
    assert_eq!(after, expected, "{what}: the pool's account after");
    let left = CpmmPool::at(key, &bench.chain())
        .unwrap()
        .tracked_reserves(&bench.chain())
        .unwrap();
    let (vault_in, vault_out, left_in, left_out) = if zero_for_one {
        (
            (tracked.vault_0, left.vault_0),
            (tracked.vault_1, left.vault_1),
            left.token_0,
            left.token_1,
        )
    } else {
        (
            (tracked.vault_1, left.vault_1),
            (tracked.vault_0, left.vault_0),
            left.token_1,
            left.token_0,
        )
    };
    assert_eq!(
        vault_in.1,
        vault_in.0 + priced.input,
        "{what}: the vault in"
    );
    assert_eq!(
        vault_out.1,
        vault_out.0 - priced.output,
        "{what}: the vault out"
    );
    let owed_more = priced.protocol_fee
        + priced.fund_fee
        + if priced.creator_on_input {
            priced.creator_fee
        } else {
            0
        };
    assert_eq!(
        (left_in, left_out),
        (
            reserve_in + priced.input - owed_more,
            reserve_out - priced.output - priced.output_fee()
        ),
        "{what}: the reserves after"
    );
    Done {
        received: received as u64,
        paid: paid as u64,
        units,
        declared: ran.leg.compute_units,
        priced,
        event: said,
        within_the_limit,
    }
}

/// The first amount of the ladder, from a thousand atoms, that the pool
/// prices for `input`, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER[1..].iter().find_map(|amount| {
        quote(bench, pool, input, *amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (*amount, quoted.amount))
    })
}

/// **Who refuses a swap, and how**: an error of a program's own, by its
/// number (the venue's, or a token program it calls); the venue's program
/// stopped by a panic, which the runtime reports as a program that failed
/// to complete; or the runtime itself, in its own words.
#[derive(Debug, Clone, Copy)]
enum By {
    Code(Address, u32),
    Panic,
    Runtime(&'static str),
}

impl By {
    fn holds(self, what: &str, why: &str) {
        let held = match self {
            By::Code(program, code) => is_the_venues(why, &program, code),
            By::Panic => {
                why.starts_with("InstructionError(")
                    && why.contains(", ProgramFailedToComplete) | ")
                    && why.contains(&format!(
                        "Program {} failed: SBF program Panicked",
                        program::PROGRAM
                    ))
            }
            By::Runtime(words) => why.starts_with("InstructionError(") && why.contains(words),
        };
        assert!(held, "{what}: refused, and not as {self:?}: {why}");
    }
}

/// The venue's own error `code`.
const fn venue(code: u32) -> By {
    By::Code(program::PROGRAM, code)
}

/// **A swap the module refuses for its size is one the program
/// refuses**: the same swap, built for one atom out, is sent all the
/// same, and the refusal is `by`'s.
fn refused_by_both(case: &Case, fresh: &Bench, input: &Address, amount: u64, by: By) -> String {
    let pool = open(fresh, case);
    let mut bench = fresh.clone();
    let req = request(&bench, &*pool, input, amount, 1, Mode::ExactIn);
    let sent = swap(&mut bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{input} {amount}: {decline}"));
    let why = sent
        .outcome
        .err()
        .unwrap_or_else(|| panic!("{input} {amount}: the module refuses and the program ran"));
    by.holds(&format!("{input} {amount}"), &why);
    why
}

/// **The program refuses the swap of a pool as it trades, sent to the
/// chain as `written`**: the leg is built on `fresh`, where the module
/// builds one, for `amount` of `input` in `mode` with no limit to speak
/// of, and run on `written`. The refusal is `by`'s.
#[allow(clippy::too_many_arguments)]
fn refused_as_written(
    what: &str,
    case: &Case,
    fresh: &Bench,
    written: &Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
    by: By,
) -> String {
    let why = run_as_written(case, fresh, written, input, amount, mode)
        .err()
        .unwrap_or_else(|| panic!("{what}: the program ran it"));
    by.holds(what, &why);
    why
}

/// The leg built on `fresh` for `amount` of `input` in `mode`, with a
/// minimum of one atom or a maximum of a quarter of the most there is,
/// run on `written`: what the trader gave and received, or the runtime's
/// word.
fn run_as_written(
    case: &Case,
    fresh: &Bench,
    written: &Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Result<(u64, u64), String> {
    let pool = open(fresh, case);
    let side = pool.pair().side(input).unwrap();
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, 1),
        Mode::ExactOut => (u64::MAX / 4, amount),
    };
    let req = request(fresh, &*pool, input, amount_in, amount_out, mode);
    let leg = pool
        .leg(&req, &fresh.chain(), &fresh.clock())
        .unwrap_or_else(|decline| panic!("{input}: {decline}"));
    let mut bench = written.clone();
    let trader = bench.trader;
    bench
        .fund(&trader, input, &side.token_program, amount_in)
        .unwrap();
    let outcome = bench.run(&leg)?;
    Ok((
        (-outcome.token_delta(&leg.source)) as u64,
        outcome.token_delta(&leg.destination) as u64,
    ))
}

/// The cases, each with its pool's two mints: token 0 and token 1.
fn pools() -> Vec<(String, Case, Bench, Address, Address)> {
    recorded(CASES)
        .into_iter()
        .map(|(name, case, bench)| {
            let on_chain = state(&bench, &pool_of(&case));
            (
                name,
                case,
                bench,
                on_chain.token_0_mint,
                on_chain.token_1_mint,
            )
        })
        .collect()
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets and in each mode, was recorded or was asked for at
/// the slot and found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = open(&fresh, &case);
        for input in [token_0, token_1] {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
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
    assert_eq!((read, named), (172, 16640), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool; and where the module has no number, the
/// program refuses the swap, for paying nothing.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut past_the_limit) = (0, 0, 0);
    let (mut withheld, mut creators_on_output, mut described) = (0, 0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = open(&fresh, &case);
        for input in [token_0, token_1] {
            for amount in LADDER {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        let done =
                            held_counted(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                        println!(
                            "{name}: {amount} of {input}: {} out, burnt {} of {}",
                            done.received, done.units, done.declared
                        );
                        ran_all += 1;
                        past_the_limit += u32::from(!done.within_the_limit);
                        withheld += u32::from(
                            done.event.input_transfer_fee + done.event.output_transfer_fee > 0,
                        );
                        creators_on_output += u32::from(done.priced.output_fee() > 0);
                    }
                    Err(Refusal::NoDepth) => {
                        let why = refused_by_both(
                            &case,
                            &fresh,
                            &input,
                            amount,
                            venue(NOT_MORE_THAN_NOTHING),
                        );
                        println!("{name}: {amount} of {input}: refused by both ({why})");
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
        // What the descriptor says of the venue holds on a swap of each
        // side that the pool prices.
        for input in [token_0, token_1] {
            let Some((amount, quoted)) = priced(&fresh, &*pool, &input) else {
                // The pool of one atom of a token pays none of it.
                assert_eq!(name, ONE_ATOM);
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
    assert_eq!(
        (ran_all, refused, past_the_limit),
        (343, 73, 0),
        "swaps to the atom, refused by both, held to all but the compute"
    );
    assert_eq!(
        (withheld, creators_on_output, described),
        (52, 66, 51),
        "swaps a mint withheld a part of, swaps with the creator's fee on the output, ways held \
         to the descriptor"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, each way, from an atom to a seventh of the reserve; and all the
/// pool holds of a token, or more, has no price and is refused, by a
/// panic of the program's.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut no_price, mut refused, mut past_the_limit) = (0, 0, 0, 0);
    let (mut withheld, mut creators_on_output, mut under_half) = (0, 0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = open(&fresh, &case);
        let reserves = typed(&fresh, &case)
            .tracked_reserves(&fresh.chain())
            .unwrap();
        for (input, reserve_in, reserve_out) in [
            (token_1, reserves.token_1, reserves.token_0),
            (token_0, reserves.token_0, reserves.token_1),
        ] {
            for want in [
                1,
                reserve_out / 1_000_000,
                reserve_out / 1_000,
                reserve_out / 7,
            ] {
                if want == 0 {
                    continue;
                }
                match quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = fresh.clone();
                        let done =
                            held_counted(&name, &case, &mut bench, &input, want, Mode::ExactOut);
                        assert_eq!(done.received, want, "{name}");
                        assert!(done.paid > 0, "{name}");
                        println!(
                            "{name}: {want} out for {input}: {} in, burnt {} of {}",
                            done.paid, done.units, done.declared
                        );
                        ran_all += 1;
                        past_the_limit += u32::from(!done.within_the_limit);
                        withheld += u32::from(
                            done.event.input_transfer_fee + done.event.output_transfer_fee > 0,
                        );
                        creators_on_output += u32::from(done.priced.output_fee() > 0);
                        // The pool is owed an atom for an output worth
                        // under half of one: the curve's division rounds
                        // up whatever its quotient.
                        let given = u128::from(done.priced.output + done.priced.output_fee());
                        let owed = u128::from(reserve_in) * given;
                        under_half += u32::from(2 * owed < u128::from(reserve_out) - given);
                    }
                    Err(Refusal::NoDepth) => no_price += 1,
                    Err(other) => panic!("{name}: {want} out for {input}: {other}"),
                }
            }
            // All of the reserve, and an atom more: no price, and the
            // program does not pay it.
            for want in [reserve_out, reserve_out + 1] {
                assert_eq!(
                    quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST),
                    Err(Refusal::NoDepth),
                    "{name}: {want}"
                );
                refused_as_written(
                    &format!("{name}: {want} out for {input}"),
                    &case,
                    &fresh,
                    &fresh,
                    &input,
                    want,
                    Mode::ExactOut,
                    By::Panic,
                );
                refused += 1;
            }
        }
    }
    assert_eq!(
        (ran_all, no_price, refused, past_the_limit),
        (192, 1, 104, 0),
        "pinned swaps, with no price, refused by both, held to all but the compute"
    );
    assert_eq!(
        (withheld, creators_on_output, under_half),
        (32, 44, 28),
        "pinned swaps a mint withheld a part of, with the creator's fee on the output, owed an          atom for under half of one"
    );
}

/// **A leg for another wallet pays that wallet**, each way: the program
/// pays into the token account its instruction names, whoever owns it.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let (mut paid_all, mut past_the_limit) = (0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [token_0, token_1] {
            assert!(
                MODULE.info().pays_another_wallet(&pair, &input),
                "{name}: {input}"
            );
            let what = format!("{name}: {input} for another wallet");
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                assert_eq!(name, ONE_ATOM);
                continue;
            };
            let mut bench = fresh.clone();
            let mut req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            req.recipient = ANOTHER;
            one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            past_the_limit += u32::from(!held_to(
                &what,
                &bench,
                &case,
                &*pool,
                &req,
                &ran,
                (amount, pays),
            ));
            let paid = ran.outcome.tokens[&ran.leg.destination]
                .1
                .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
            assert_eq!(paid.owner, ANOTHER, "{what}: whose account was paid");
            assert_eq!(paid.amount, pays, "{what}: what it was paid");
            paid_all += 1;
        }
    }
    // None past its limit: `dad-tx` counts the creation that finds the
    // trader's account beside the one that creates the other wallet's.
    assert_eq!(
        (paid_all, past_the_limit),
        (51, 0),
        "legs for another wallet, held to all but the compute"
    );
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's, and the two of them are the
/// only signers. A swap creates nothing and extends nothing: the leg
/// declares no rent, and the trader, who signs and is named read-only,
/// has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let (mut ran_all, mut past_the_limit) = (0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = open(&fresh, &case);
        for input in [token_0, token_1] {
            let Some((amount, _)) = priced(&fresh, &*pool, &input) else {
                assert_eq!(name, ONE_ATOM);
                continue;
            };
            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let trader = bench.trader;
            let lamports = bench.account(&trader).unwrap().lamports;
            let done = held_counted(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
            assert_eq!(
                bench.account(&trader).unwrap().lamports,
                lamports,
                "{name}: the trader's lamports"
            );
            ran_all += 1;
            past_the_limit += u32::from(!done.within_the_limit);
        }
    }
    assert_eq!(
        (ran_all, past_the_limit),
        (51, 0),
        "swaps another wallet paid for, held to all but the compute"
    );
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program takes, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let (mut ran_all, mut no_price, mut past_the_limit) = (0, 0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = open(&fresh, &case);
        for (input, built_for, written) in [
            (token_1, 10_000_000u64, 3_333_333u64),
            (token_1, 1_000_000, 4_000_000),
            (token_0, 9_000_000, 2_000_000),
            (token_0, 1_000_000, 5_000_000),
        ] {
            let what = format!("{name}: {written} of {input} written over {built_for}");
            let ask =
                |amount: u64| quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
            let (Ok(_), Ok(other)) = (ask(built_for), ask(written)) else {
                no_price += 1;
                continue;
            };
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, written)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let amounts = (written, other.amount);
            past_the_limit +=
                u32::from(!held_to(&what, &bench, &case, &*pool, &req, &ran, amounts));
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
        (ran_all, no_price, past_the_limit),
        (97, 7, 0),
        "legs run with another input, without a price, held to all but the compute"
    );
}

/// **A minimum of zero is the request's, and the program takes it.** A
/// leg built for a request that asks nothing writes zero, and the program
/// runs it and pays the quote. A swap too small to pay an atom has no
/// quote, and the program refuses it whatever it is asked: nobody gives
/// its input for nothing here.
#[test]
fn a_minimum_of_zero_is_the_requests_and_the_program_takes_it() {
    let (mut paid, mut refused, mut past_the_limit) = (0, 0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [token_0, token_1] {
            let side = pair.side(&input).unwrap();
            for amount in [1, 1_000, 1_000_000, 1_000_000_000] {
                let what = format!("{name}: {amount} of {input}, asked nothing");
                let req = request(&fresh, &*pool, &input, amount, 0, Mode::ExactIn);
                assert_eq!(req.min_out(), 0);
                let leg = pool
                    .leg(&req, &fresh.chain(), &fresh.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                // The leg is the instruction of the row's rule, and the
                // minimum is where the rule says: zero here.
                let rule = &MODULE.row().rules[0];
                let at = usize::from(rule.min_off);
                assert_eq!(leg.swap.data[..8], rule.disc, "{what}");
                assert_eq!(leg.swap.data.len(), usize::from(rule.data_len), "{what}");
                assert_eq!(leg.swap.data[at..at + 8], [0; 8], "{what}");
                let mut bench = fresh.clone();
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
                let creations = creations(&bench, &leg);
                let outcome = bench.run(&leg);
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        // At the quote, one atom more is refused.
                        let at_quote =
                            request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        one_atom_short(&fresh, &*pool, &at_quote, EXCEEDED_SLIPPAGE)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        // The program reads its minimum where the row's
                        // rule says: one atom more than the quote, written
                        // there over the leg's zero, is refused for it.
                        let mut floored = leg.clone();
                        floored.swap.data[at..at + 8]
                            .copy_from_slice(&(quoted.amount + 1).to_le_bytes());
                        venue_refuses(&fresh, &*pool, &at_quote, &floored, EXCEEDED_SLIPPAGE)
                            .unwrap_or_else(|why| panic!("{what}: the row's minimum: {why}"));
                        let outcome = outcome.unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(
                            (
                                -outcome.token_delta(&leg.source),
                                outcome.token_delta(&leg.destination)
                            ),
                            (i128::from(amount), i128::from(quoted.amount)),
                            "{what}"
                        );
                        let ran = Ran {
                            leg: leg.clone(),
                            outcome,
                            creations,
                        };
                        let amounts = (amount, quoted.amount);
                        past_the_limit +=
                            u32::from(!held_to(&what, &bench, &case, &*pool, &req, &ran, amounts));
                        paid += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let why = outcome
                            .err()
                            .unwrap_or_else(|| panic!("{what}: the program ran it"));
                        // The program's own refusal of a swap that pays
                        // nothing, not a limit of the leg's.
                        venue(NOT_MORE_THAN_NOTHING).holds(&what, &why);
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    assert_eq!(
        (paid, refused, past_the_limit),
        (140, 68, 0),
        "swaps asked nothing that paid the quote, refused for paying nothing, held to all but          the compute"
    );
}

/// **A swap sent alone is run with the flags its leg gives.** With the
/// wallet's token accounts there before it and nothing beside the leg, an
/// account is writable only where the swap's own instruction says so:
/// each way and in each mode the program runs it and pays the quote to
/// the atom, so no account the leg names read-only is written, the
/// trader's wallet among them. And each of the six accounts the leg names
/// writable is one the program writes: with any one of them named
/// read-only, the swap is refused.
#[test]
fn a_swap_sent_alone_is_run_with_the_flags_its_leg_gives() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = open(&fresh, &case);
        let key = pool.key();
        let pair = pool.pair();
        for input in [token_0, token_1] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                assert_eq!(name, ONE_ATOM);
                continue;
            };
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("{name}: {amount} of {input}, {mode:?}, alone");
                let mut bench = fresh.clone();
                let done = held_on(
                    &what,
                    &case,
                    &mut bench,
                    &*pool,
                    &input,
                    match mode {
                        Mode::ExactIn => amount,
                        Mode::ExactOut => pays,
                    },
                    mode,
                    true,
                );
                assert!(done.paid > 0 && done.received > 0, "{what}");
                // Alone, a transaction is its swap: within its limit.
                assert!(done.within_the_limit, "{what}");
                ran_all += 1;
            }
            let req = request(&fresh, &*pool, &input, amount, pays, Mode::ExactIn);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let writable: Vec<Address> = leg
                .swap
                .accounts
                .iter()
                .filter(|meta| meta.is_writable)
                .map(|meta| meta.pubkey)
                .collect();
            let on_chain = state(&fresh, &key);
            assert_eq!(writable.len(), 6, "{name}");
            assert_eq!(writable[0], key, "{name}");
            assert_eq!(writable[5], on_chain.observation_key, "{name}");
            // The same leg with `account` named read-only, sent alone.
            let read_only = |account: &Address| {
                let mut bench = fresh.clone();
                let side = pair.side(&input).unwrap();
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
                bench.create_token_accounts(&leg).unwrap();
                let mut named = leg.clone();
                for meta in named.swap.accounts.iter_mut() {
                    if meta.pubkey == *account {
                        meta.is_writable = false;
                    }
                }
                bench.run_alone(&named)
            };
            for account in &writable {
                let why = read_only(account)
                    .err()
                    .unwrap_or_else(|| panic!("{name}: the swap ran with {account} read-only"));
                // The program's own check of every account it writes.
                venue(NOT_WRITABLE).holds(&format!("{name}: {account} read-only"), &why);
                refused += 1;
            }
        }
    }
    assert_eq!(
        (ran_all, refused),
        (102, 306),
        "swaps sent alone, and refused with an account read-only"
    );
}

// Where the program keeps what the proofs write: in a pool's account, in
// a config's, in a token account's and in a mint's.
const AT_BUMP: usize = 328;
const AT_STATUS: usize = 329;
const AT_PROTOCOL_0: usize = 341;
const AT_PROTOCOL_1: usize = 349;
const AT_FUND_0: usize = 357;
const AT_FUND_1: usize = 365;
const AT_OPEN_TIME: usize = 373;
const AT_CREATOR_SIDE: usize = 389;
const AT_CREATOR_ON: usize = 390;
const AT_CREATOR_0: usize = 397;
const AT_CREATOR_1: usize = 405;
const AT_CONFIG_FLAG: usize = 9;
const AT_TRADE_RATE: usize = 12;
const AT_PROTOCOL_RATE: usize = 20;
const AT_FUND_RATE: usize = 28;
const AT_CREATOR_RATE: usize = 108;
const AT_ACCOUNT_MINT: usize = 0;
const AT_ACCOUNT_OWNER: usize = 32;
const AT_ACCOUNT_AMOUNT: usize = 64;
const AT_ACCOUNT_STATE: usize = 108;

/// Where the value of the extension of type `kind` starts in a
/// Token-2022 mint's bytes.
fn extension_at(mint: &[u8], kind: u16) -> Option<usize> {
    let mut at = 166;
    while at + 4 <= mint.len() {
        let this = u16::from_le_bytes(mint[at..at + 2].try_into().unwrap());
        let len = usize::from(u16::from_le_bytes(mint[at + 2..at + 4].try_into().unwrap()));
        if this == 0 {
            return None;
        }
        if this == kind {
            return Some(at + 4);
        }
        at += 4 + len;
    }
    None
}

/// Writes the two schedules of a mint's transfer fee: the epoch each is
/// from, its maximum and its rate in basis points.
fn write_transfer_fee(
    bench: &mut Bench,
    mint: &Address,
    older: (u64, u64, u16),
    newer: (u64, u64, u16),
) {
    let data = bench.account(mint).unwrap().data;
    let value = extension_at(&data, 1).expect("a mint with a transfer fee");
    for (at, (epoch, maximum, bps)) in [(value + 72, older), (value + 90, newer)] {
        write(bench, mint, at, &epoch.to_le_bytes());
        write(bench, mint, at + 8, &maximum.to_le_bytes());
        write(bench, mint, at + 16, &bps.to_le_bytes());
    }
}

/// The pool `name`, alone.
fn one(name: &str) -> (Case, Bench, Address, Address) {
    let (_, case, bench) = recorded(name).remove(0);
    let on_chain = state(&bench, &pool_of(&case));
    (case, bench, on_chain.token_0_mint, on_chain.token_1_mint)
}

/// **A swap each way and in each mode on `bench`, each held to its
/// quote**: an input that is a thousandth of what the pool holds of it,
/// and the output that pays, pinned. How many ran.
fn each_way(name: &str, case: &Case, bench: &Bench) -> u32 {
    let reserves = typed(bench, case).tracked_reserves(&bench.chain()).unwrap();
    let on_chain = state(bench, &pool_of(case));
    let mut ran = 0;
    for (input, reserve_in) in [
        (on_chain.token_0_mint, reserves.token_0),
        (on_chain.token_1_mint, reserves.token_1),
    ] {
        let amount = (reserve_in / 1_000).max(1_000) + 7;
        let mut exact_in = bench.clone();
        let done = held(name, case, &mut exact_in, &input, amount, Mode::ExactIn);
        let mut pinned = bench.clone();
        held(
            name,
            case,
            &mut pinned,
            &input,
            done.received,
            Mode::ExactOut,
        );
        ran += 2;
    }
    ran
}

/// **A pool prices on its vaults less the fees it owes out of them**:
/// the protocol's, the fund's and the creator's, of each token. The
/// recorded pool owes all three, in both tokens: the reserves the module
/// tells are the vaults' balances less those, they are the two numbers
/// the program's event states for every swap, and a price on the balances
/// themselves is another number. Then the fees owed are written: at half
/// of each vault, spread over the three counts, the swaps still pay the
/// quote to the atom; at all of a vault there is no depth, an atom more
/// the state does not read, and a sum past an amount is none; the program
/// refuses each.
#[test]
fn a_pool_prices_on_its_vaults_less_the_fees_it_owes() {
    let name = "raydium-cpmm-creator-both";
    let (case, fresh, token_0, token_1) = one(name);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    for owed in [
        on_chain.protocol_fees_token_0,
        on_chain.protocol_fees_token_1,
        on_chain.fund_fees_token_0,
        on_chain.fund_fees_token_1,
        on_chain.creator_fees_token_0,
        on_chain.creator_fees_token_1,
    ] {
        assert!(owed > 0, "{name}");
    }
    let pool = typed(&fresh, &case);
    let reserves = pool.tracked_reserves(&fresh.chain()).unwrap();
    assert_eq!(
        (reserves.vault_0, reserves.vault_1),
        (
            balance(&fresh, &on_chain.token_0_vault),
            balance(&fresh, &on_chain.token_1_vault)
        )
    );
    assert_eq!(
        (reserves.token_0, reserves.token_1),
        (
            reserves.vault_0
                - on_chain.protocol_fees_token_0
                - on_chain.fund_fees_token_0
                - on_chain.creator_fees_token_0,
            reserves.vault_1
                - on_chain.protocol_fees_token_1
                - on_chain.fund_fees_token_1
                - on_chain.creator_fees_token_1
        )
    );
    // Each way, held to the reserves the program states.
    let (mut ran_all, mut others) = (0, 0);
    for amount in LADDER {
        for (input, vault_in, vault_out) in [
            (token_0, reserves.vault_0, reserves.vault_1),
            (token_1, reserves.vault_1, reserves.vault_0),
        ] {
            let opened = open(&fresh, &case);
            let Ok(quoted) = quote(
                &fresh,
                &*opened,
                &input,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            ) else {
                continue;
            };
            let mut bench = fresh.clone();
            held(name, &case, &mut bench, &input, amount, Mode::ExactIn);
            ran_all += 1;
            // The same swap priced on what the vaults hold.
            let rates = pool.rates(&input, &fresh.chain()).unwrap();
            let on_vaults = price::exact_in(amount, vault_in, vault_out, &rates).unwrap();
            others += u32::from(on_vaults.output != quoted.amount);
        }
    }
    assert_eq!(
        (ran_all, others),
        (13, 13),
        "swaps, and the ones a price on the vaults gets wrong"
    );

    // Half of each vault owed, over the three counts.
    let mut half = fresh.clone();
    for (vault, protocol, fund, creator) in [
        (reserves.vault_0, AT_PROTOCOL_0, AT_FUND_0, AT_CREATOR_0),
        (reserves.vault_1, AT_PROTOCOL_1, AT_FUND_1, AT_CREATOR_1),
    ] {
        write(&mut half, &key, protocol, &(vault / 4).to_le_bytes());
        write(&mut half, &key, fund, &(vault / 8).to_le_bytes());
        write(&mut half, &key, creator, &(vault / 8).to_le_bytes());
    }
    let told = typed(&half, &case).tracked_reserves(&half.chain()).unwrap();
    assert_eq!(
        told.token_0,
        reserves.vault_0 - reserves.vault_0 / 4 - 2 * (reserves.vault_0 / 8)
    );
    assert_eq!(each_way(name, &case, &half), 4);

    // All of a vault owed: nothing to price on, and the program's
    // division by it stops. An atom more: the pool owes what its vault
    // does not hold. A sum past an amount is none.
    let mut refused = 0;
    let owes_too_much = Refusal::Degenerate("a vault holds less than the fees the pool owes");
    for (counts, vault) in [
        ([AT_PROTOCOL_0, AT_FUND_0, AT_CREATOR_0], reserves.vault_0),
        ([AT_PROTOCOL_1, AT_FUND_1, AT_CREATOR_1], reserves.vault_1),
    ] {
        for (n, (owed, answer, by)) in [
            (vault, Refusal::NoDepth, By::Panic),
            (vault + 1, owes_too_much.clone(), venue(INSUFFICIENT_VAULT)),
            (u64::MAX, owes_too_much.clone(), venue(INSUFFICIENT_VAULT)),
        ]
        .into_iter()
        .enumerate()
        {
            // The whole of it in one count, a count after the other.
            let mut written = fresh.clone();
            for (i, at) in counts.iter().enumerate() {
                let part = if i == n { owed } else { 0 };
                write(&mut written, &key, *at, &part.to_le_bytes());
            }
            let opened = open(&written, &case);
            for input in [token_0, token_1] {
                for (mode, amount) in [(Mode::ExactIn, 1_000_000_000), (Mode::ExactOut, 1_000)] {
                    assert_eq!(
                        quote(&written, &*opened, &input, amount, mode, Walk::WIDEST),
                        Err(answer.clone()),
                        "{owed} owed: {input}, {mode:?}"
                    );
                    let what = format!("{name}: {owed} owed of {vault}: {input}, {mode:?}");
                    refused_as_written(&what, &case, &fresh, &written, &input, amount, mode, by);
                    refused += 1;
                }
            }
        }
        // Two counts that add up past an amount: the program's own sum
        // stops, and the module opens no such pool.
        for (first, second) in [(counts[0], counts[1]), (counts[1], counts[2])] {
            let mut written = fresh.clone();
            write(&mut written, &key, first, &u64::MAX.to_le_bytes());
            write(&mut written, &key, second, &1u64.to_le_bytes());
            assert_eq!(
                MODULE
                    .open(&Candidate::account(key), &written.chain())
                    .err(),
                Some(Refusal::Degenerate(
                    "the fees the pool owes are past an amount"
                ))
            );
            for input in [token_0, token_1] {
                let what = format!("{name}: counts past an amount: {input}");
                refused_as_written(
                    &what,
                    &case,
                    &fresh,
                    &written,
                    &input,
                    1_000_000_000,
                    Mode::ExactIn,
                    venue(MATH_OVERFLOW),
                );
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 32, "refused by both");
}

/// How the program refuses a swap at rates that leave none, by the step
/// that stops: two rates of the input that add up past a u64 stop its own
/// sum; with the input pinned, fees past the input or a division by rates
/// of nothing are the curve's own refusal, and fees of exactly the whole
/// leave a swap that pays nothing; with the output pinned the same rates
/// stop the program's arithmetic, or are the curve's refusal where the
/// step is one it checks.
fn no_swap_by(rates: &price::Rates, mode: Mode) -> By {
    const WHOLE: u64 = price::RATE_DENOMINATOR;
    // The two rates of the input added past a u64: the program's own sum
    // stops.
    let Some(on_input) = rates.on_input() else {
        return By::Panic;
    };
    let nothing = rates.creator_on_input && on_input == 0;
    let on_output = rates.on_output();
    match mode {
        Mode::ExactIn => {
            if nothing || on_input > WHOLE || on_output > WHOLE {
                venue(ZERO_TRADING_TOKENS)
            } else {
                venue(NOT_MORE_THAN_NOTHING)
            }
        }
        Mode::ExactOut => {
            if nothing || on_output >= WHOLE {
                venue(ZERO_TRADING_TOKENS)
            } else {
                By::Panic
            }
        }
    }
}

/// **A swap is charged the rates of the pool's config, with the
/// creator's where the pool takes one, on the side its token is.** The
/// config and the pool's two bytes are written on a recorded pool that
/// takes no creator's fee: every side the program has, on and off, at the
/// rates of the chain's configs and at the edges of what a rate can be.
/// Where the module quotes, each way and in each mode, the program pays
/// the quote to the atom, and its event states the trade fee and the
/// creator's fee the module states, on the side the module says. Where
/// the rates leave no swap, the module has no quote and the program
/// refuses.
#[test]
fn a_swap_is_charged_the_configs_rates_on_the_creators_side() {
    let name = "raydium-cpmm-sol-usdc";
    let (case, fresh, token_0, token_1) = one(name);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    assert_eq!(
        (on_chain.creator_fee_on, on_chain.enable_creator_fee),
        (0, 0)
    );
    let (mut ran_all, mut refused, mut too_small, mut on_output) = (0, 0, 0, 0);
    let no_swap = Refusal::Degenerate(
        "the config's fees are the whole of a swap or more, or nothing where the program divides \
         by them",
    );
    for (trade, creator) in [
        // The rates of the chain's configs, lowest and highest of each.
        (2_500u64, 10_000u64),
        (50, 14_950),
        (40_000, 500),
        (2_000, 21_053),
        (300, 9_700),
        // No trade fee; no creator's rate; neither.
        (0, 5_000),
        (2_500, 0),
        (0, 0),
        // The edges: all but a millionth, the whole, and past it.
        (999_999, 0),
        (0, 999_999),
        (500_000, 499_999),
        (500_000, 500_000),
        (1_000_000, 0),
        (0, 1_000_000),
        (1_000_001, 0),
        (2_500, 1_000_001),
        (u64::MAX, 0),
        (2_500, u64::MAX),
    ] {
        for side in 0..=2u8 {
            for on in [0u8, 1] {
                let mut written = fresh.clone();
                write(
                    &mut written,
                    &on_chain.amm_config,
                    AT_TRADE_RATE,
                    &trade.to_le_bytes(),
                );
                write(
                    &mut written,
                    &on_chain.amm_config,
                    AT_CREATOR_RATE,
                    &creator.to_le_bytes(),
                );
                write(&mut written, &key, AT_CREATOR_SIDE, &[side]);
                write(&mut written, &key, AT_CREATOR_ON, &[on]);
                let pool = open(&written, &case);
                for (input, zero_for_one) in [(token_0, true), (token_1, false)] {
                    let what =
                        format!("{name}, {trade} and {creator}, side {side}, on {on}: {input}");
                    // What the pool is charged, spelled here: the
                    // creator's rate where the pool takes one, on the
                    // input where its token goes in.
                    let rates = price::Rates {
                        trade,
                        creator: if on == 1 { creator } else { 0 },
                        creator_on_input: match side {
                            0 => true,
                            1 => zero_for_one,
                            _ => !zero_for_one,
                        },
                        protocol: 120_000,
                        fund: 40_000,
                    };
                    for (mode, amount) in [
                        (Mode::ExactIn, 1_000_000_007u64),
                        (Mode::ExactOut, 1_000_003),
                    ] {
                        let quoted = quote(&written, &*pool, &input, amount, mode, Walk::WIDEST);
                        if rates.kept().is_none() {
                            assert_eq!(quoted, Err(no_swap.clone()), "{what}, {mode:?}");
                            refused_as_written(
                                &format!("{what}, {mode:?}"),
                                &case,
                                &fresh,
                                &written,
                                &input,
                                amount,
                                mode,
                                no_swap_by(&rates, mode),
                            );
                            refused += 1;
                            continue;
                        }
                        // All but a millionth of a swap leaves atoms the
                        // pool pays nothing for, and makes an output cost
                        // more than a balance holds.
                        if quoted == Err(Refusal::NoDepth) {
                            assert!(trade.max(creator) >= 499_999, "{what}");
                            refused_as_written(
                                &format!("{what}, {mode:?}"),
                                &case,
                                &fresh,
                                &written,
                                &input,
                                amount,
                                mode,
                                match mode {
                                    Mode::ExactIn => venue(NOT_MORE_THAN_NOTHING),
                                    Mode::ExactOut => By::Panic,
                                },
                            );
                            too_small += 1;
                            continue;
                        }
                        let mut bench = written.clone();
                        let done = held(&what, &case, &mut bench, &input, amount, mode);
                        assert_eq!(done.priced.creator_on_input, rates.creator_on_input);
                        assert_eq!(
                            done.event.creator_fee > 0,
                            rates.creator > 0,
                            "{what}, {mode:?}"
                        );
                        on_output += u32::from(done.priced.output_fee() > 0);
                        assert_eq!(
                            typed(&written, &case).rates(&input, &written.chain()),
                            Ok(rates),
                            "{what}"
                        );
                        ran_all += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        (ran_all, refused, too_small, on_output),
        (274, 156, 2, 34),
        "swaps at written rates, refused by both for the rates, and for the amount, swaps with \
         the creator's fee on the output"
    );
}

/// **The protocol's and the fund's shares are parts of the trade fee**,
/// rounded down, and change nothing of what a swap pays: written from
/// nothing to the whole of it each, the swaps pay the same quote and the
/// pool's account counts the shares the module states.
#[test]
fn the_protocols_and_the_funds_shares_change_nothing_of_what_a_swap_pays() {
    let name = "raydium-cpmm-creator-token-1";
    let (case, fresh, token_0, token_1) = one(name);
    let on_chain = state(&fresh, &pool_of(&case));
    let paid = |bench: &Bench, input: &Address| {
        let mut bench = bench.clone();
        held(name, &case, &mut bench, input, 1_000_000_007, Mode::ExactIn)
    };
    let (as_recorded_0, as_recorded_1) = (paid(&fresh, &token_0), paid(&fresh, &token_1));
    let mut ran_all = 0;
    for (protocol, fund) in [
        (0u64, 0u64),
        (120_000, 40_000),
        (1, 999_999),
        (500_000, 500_000),
        (1_000_000, 0),
        (0, 1_000_000),
        (1_000_000, 1_000_000),
    ] {
        let mut written = fresh.clone();
        write(
            &mut written,
            &on_chain.amm_config,
            AT_PROTOCOL_RATE,
            &protocol.to_le_bytes(),
        );
        write(
            &mut written,
            &on_chain.amm_config,
            AT_FUND_RATE,
            &fund.to_le_bytes(),
        );
        for (input, as_recorded) in [(token_0, &as_recorded_0), (token_1, &as_recorded_1)] {
            let done = paid(&written, &input);
            assert_eq!(done.received, as_recorded.received, "{protocol}, {fund}");
            let share = |rate: u64| {
                (u128::from(done.priced.trade_fee) * u128::from(rate) / 1_000_000) as u64
            };
            assert_eq!(
                (done.priced.protocol_fee, done.priced.fund_fee),
                (share(protocol), share(fund)),
                "{protocol}, {fund}"
            );
            ran_all += 1;
        }
        assert_eq!(each_way(name, &case, &written), 4);
    }
    assert_eq!(ran_all, 14);
}

/// **A pool swaps by the one bit of its status that disables swaps, and
/// from the second it opens at.** The status and the time are written on
/// a recorded pool. With the bit clear, whatever the others say, the
/// swaps pay the quote; with it set there is no quote and no leg, and the
/// program refuses the swap built while the pool traded. The time a pool
/// opens at is an unsigned number of seconds: at it the pool trades, a
/// second before it does not, and one past the largest second a clock
/// tells is never reached.
#[test]
fn a_pool_swaps_by_its_status_and_from_the_time_it_opens() {
    let name = "raydium-cpmm-sol-usdc";
    let (case, fresh, token_0, token_1) = one(name);
    let key = pool_of(&case);
    let (mut ran_all, mut refused) = (0, 0);
    let no_leg = |bench: &Bench| {
        let pool = open(bench, &case);
        for input in [token_0, token_1] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let req = request(bench, &*pool, &input, 1_000_000, 1, mode);
                assert!(pool.leg(&req, &bench.chain(), &bench.clock()).is_err());
            }
        }
    };
    for status in [0u8, 1, 2, 3, 8, 0x10, 0xf8, 0xfb] {
        let mut written = fresh.clone();
        write(&mut written, &key, AT_STATUS, &[status]);
        let pool = open(&written, &case);
        trades_by_its_bytes(&MODULE, &written, &*pool, true, &format!("status {status}"))
            .unwrap_or_else(|why| panic!("{why}"));
        ran_all += each_way(name, &case, &written);
        assert_eq!(state(&written, &key).status, status);
    }
    for status in [4u8, 5, 6, 7, 0xc, 0xfc, 0xff] {
        let mut written = fresh.clone();
        write(&mut written, &key, AT_STATUS, &[status]);
        let pool = open(&written, &case);
        // Its bytes stop it: a caller learns so from the account.
        trades_by_its_bytes(
            &MODULE,
            &written,
            &*pool,
            false,
            &format!("status {status}"),
        )
        .unwrap_or_else(|why| panic!("{why}"));
        for input in [token_0, token_1] {
            for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                assert_eq!(
                    quote(&written, &*pool, &input, amount, mode, Walk::WIDEST),
                    Err(Refusal::Inactive("the pool's swaps are disabled")),
                    "status {status}"
                );
                let what = format!("{name}, status {status}: {input}, {mode:?}");
                refused_as_written(
                    &what,
                    &case,
                    &fresh,
                    &written,
                    &input,
                    amount,
                    mode,
                    venue(NOT_APPROVED),
                );
                refused += 1;
            }
            assert_eq!(
                typed(&written, &case).fee_bps(&input, &written.chain(), &written.clock()),
                Err(Refusal::Inactive("the pool's swaps are disabled"))
            );
        }
        no_leg(&written);
    }

    // The time it opens at, around the clock.
    let now = fresh.clock().unix_timestamp;
    let opening = |opens: u64| {
        let mut bench = fresh.clone();
        write(&mut bench, &key, AT_OPEN_TIME, &opens.to_le_bytes());
        bench
    };
    for opens in [now as u64, now as u64 - 1, 0] {
        ran_all += each_way(name, &case, &opening(opens));
    }
    for opens in [now as u64 + 1, now as u64 + 86_400, 1 << 63, u64::MAX] {
        let ahead = opening(opens);
        let pool = open(&ahead, &case);
        // Refused for the clock, not for its bytes: by its bytes it
        // trades.
        trades_by_its_bytes(
            &MODULE,
            &ahead,
            &*pool,
            true,
            &format!("opening at {opens}"),
        )
        .unwrap_or_else(|why| panic!("{why}"));
        for input in [token_0, token_1] {
            for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                assert_eq!(
                    quote(&ahead, &*pool, &input, amount, mode, Walk::WIDEST),
                    Err(Refusal::Inactive("the pool is not open yet")),
                    "opening at {opens}"
                );
                let what = format!("{name}, opening at {opens}: {input}, {mode:?}");
                refused_as_written(
                    &what,
                    &case,
                    &fresh,
                    &ahead,
                    &input,
                    amount,
                    mode,
                    venue(NOT_APPROVED),
                );
                refused += 1;
            }
        }
        no_leg(&ahead);
    }
    // A second later the pool that opens a second on trades: the clock
    // is what moved.
    let mut later = opening(now as u64 + 1);
    set_time(&mut later, now + 1);
    ran_all += each_way(name, &case, &later);
    // And a pool that is open is closed to a clock set before it opened.
    let mut earlier = opening(now as u64);
    set_time(&mut earlier, now - 1);
    let pool = open(&earlier, &case);
    assert_eq!(
        quote(
            &earlier,
            &*pool,
            &token_0,
            1_000_000,
            Mode::ExactIn,
            Walk::WIDEST
        ),
        Err(Refusal::Inactive("the pool is not open yet"))
    );
    assert_eq!((ran_all, refused), (48, 44), "swaps, and refused by both");
}

/// **An account that does not read as the program reads it is no pool
/// and no config**, for the module and for the program: a byte short of
/// the length the program reads, another first eight bytes, another
/// owner, a flag of the config that is neither set nor clear, a side of
/// the creator's fee the program does not have, a bump that is not the
/// vaults' authority's. Longer than the program makes them, both read
/// the same account.
#[test]
fn an_account_that_does_not_read_is_refused_by_both() {
    let name = "raydium-cpmm-sol-usdc";
    let (case, fresh, token_0, token_1) = one(name);
    let key = pool_of(&case);
    let config_key = state(&fresh, &key).amm_config;
    let (mut refused, mut ran_all) = (0, 0);
    let not_opened = |bench: &Bench| {
        MODULE
            .open(&Candidate::account(key), &bench.chain())
            .err()
            .unwrap_or_else(|| panic!("{name}: the module opened it"))
    };
    let mut both_refuse = |what: &str, written: &Bench, by: By| {
        for input in [token_0, token_1] {
            for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                let what = format!("{name}, {what}: {input}, {mode:?}");
                refused_as_written(&what, &case, &fresh, written, &input, amount, mode, by);
                refused += 1;
            }
        }
    };

    // The pool's account.
    let not_a_pool = Refusal::Degenerate("the account is not a pool");
    let mut short = fresh.clone();
    resize(&mut short, &key, PoolState::LEN - 1);
    assert_eq!(not_opened(&short), not_a_pool);
    both_refuse("a pool a byte short", &short, By::Panic);
    let mut other = fresh.clone();
    write(&mut other, &key, 0, &[0]);
    assert_eq!(not_opened(&other), not_a_pool);
    both_refuse(
        "a pool of another discriminator",
        &other,
        venue(OTHER_DISCRIMINATOR),
    );
    let mut foreign = fresh.clone();
    let mut account = foreign.account(&key).unwrap();
    account.owner = TOKEN_PROGRAM;
    foreign.svm.set_account(key, account).unwrap();
    assert_eq!(not_opened(&foreign).label(), "degenerate");
    both_refuse("a pool of another program", &foreign, venue(OTHER_OWNER));
    for side in [3u8, 255] {
        for on in [0u8, 1] {
            let mut written = fresh.clone();
            write(&mut written, &key, AT_CREATOR_SIDE, &[side]);
            write(&mut written, &key, AT_CREATOR_ON, &[on]);
            assert_eq!(
                not_opened(&written),
                Refusal::Unsupported("a side of the creator's fee this module does not know")
            );
            both_refuse(
                &format!("a creator's side of {side}"),
                &written,
                venue(INVALID_FEE_MODEL),
            );
        }
    }
    // The bump: the program signs for the vaults with it, and the
    // runtime refuses the signature of another address, or the bump of
    // none.
    for (bump, by) in [
        (252u8, By::Runtime(", PrivilegeEscalation) | ")),
        (0, By::Runtime(", PrivilegeEscalation) | ")),
        (
            254,
            By::Runtime("Could not create program address with signer seeds"),
        ),
        (
            255,
            By::Runtime("Could not create program address with signer seeds"),
        ),
    ] {
        let mut written = fresh.clone();
        write(&mut written, &key, AT_BUMP, &[bump]);
        assert_eq!(
            not_opened(&written),
            Refusal::Degenerate("the pool's bump is not its vaults' authority's")
        );
        both_refuse(&format!("a bump of {bump}"), &written, by);
    }

    // The config.
    let unread = Refusal::Degenerate("the pool's config does not read");
    let no_quote = |bench: &Bench, answer: &Refusal| {
        let pool = open(bench, &case);
        for input in [token_0, token_1] {
            for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                let quoted = quote(bench, &*pool, &input, amount, mode, Walk::WIDEST);
                if answer.label() == "degenerate" && *answer != unread {
                    assert_eq!(quoted.map_err(|r| r.label()), Err("degenerate"));
                } else {
                    assert_eq!(quoted, Err(answer.clone()));
                }
            }
        }
    };
    let mut short = fresh.clone();
    resize(&mut short, &config_key, AmmConfig::LEN - 1);
    no_quote(&short, &unread);
    both_refuse("a config a byte short", &short, venue(DOES_NOT_READ));
    let mut other = fresh.clone();
    write(&mut other, &config_key, 0, &[0]);
    no_quote(&other, &unread);
    both_refuse(
        "a config of another discriminator",
        &other,
        venue(OTHER_DISCRIMINATOR),
    );
    for flag in [2u8, 255] {
        let mut written = fresh.clone();
        write(&mut written, &config_key, AT_CONFIG_FLAG, &[flag]);
        no_quote(&written, &unread);
        both_refuse(
            &format!("a config's flag of {flag}"),
            &written,
            venue(DOES_NOT_READ),
        );
    }
    let mut foreign = fresh.clone();
    let mut account = foreign.account(&config_key).unwrap();
    account.owner = TOKEN_PROGRAM;
    foreign.svm.set_account(config_key, account).unwrap();
    no_quote(&foreign, &Refusal::Degenerate("another owner"));
    both_refuse("a config of another program", &foreign, venue(OTHER_OWNER));

    // Longer, or with the config's flag set: the same accounts.
    let as_recorded = |input: &Address| {
        quote(
            &fresh,
            &*open(&fresh, &case),
            input,
            1_000_000_007,
            Mode::ExactIn,
            Walk::WIDEST,
        )
    };
    for (what, account, len) in [
        ("a pool a byte long", key, PoolState::LEN + 1),
        ("a pool of 700 bytes", key, 700),
        ("a config a byte long", config_key, AmmConfig::LEN + 1),
        ("a config of 300 bytes", config_key, 300),
    ] {
        let mut longer = fresh.clone();
        resize(&mut longer, &account, len);
        for input in [token_0, token_1] {
            assert_eq!(
                quote(
                    &longer,
                    &*open(&longer, &case),
                    &input,
                    1_000_000_007,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                as_recorded(&input),
                "{what}"
            );
        }
        ran_all += each_way(&format!("{name}, {what}"), &case, &longer);
    }
    let mut flagged = fresh.clone();
    write(&mut flagged, &config_key, AT_CONFIG_FLAG, &[1]);
    ran_all += each_way(name, &case, &flagged);
    assert_eq!((refused, ran_all), (64, 20), "refused by both, and swaps");
}

/// **Where the module refuses and the program would trade**, on states
/// no chain has: each is the module's choice, said on its page, and this
/// is the program's side of it.
///
/// A pool's flag for its creator's fee is one byte, 0 or 1 on every pool
/// the program made. Written to anything else, the proved build reads it
/// as off and runs the swap at the trade fee alone; the module opens no
/// such pool. And the program checks nothing of who holds the vault a
/// swap pays into: with that vault handed to another holder it runs the
/// swap, where the module has no quote for a pool that could not pay out
/// of it; the other way the token program refuses the payment.
#[test]
fn the_module_refuses_two_states_the_program_would_trade() {
    let name = "raydium-cpmm-sol-usdc";
    let (case, fresh, token_0, token_1) = one(name);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    let off = |input: &Address| {
        quote(
            &fresh,
            &*open(&fresh, &case),
            input,
            1_000_000_007,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap()
        .amount
    };
    let mut ran_all = 0;
    for flag in [2u8, 3, 128, 255] {
        for side in 0..=2u8 {
            let mut written = fresh.clone();
            write(&mut written, &key, AT_CREATOR_ON, &[flag]);
            write(&mut written, &key, AT_CREATOR_SIDE, &[side]);
            assert_eq!(
                MODULE
                    .open(&Candidate::account(key), &written.chain())
                    .err(),
                Some(Refusal::Degenerate(
                    "the pool's creator fee is neither on nor off"
                ))
            );
            for input in [token_0, token_1] {
                let (paid, received) = run_as_written(
                    &case,
                    &fresh,
                    &written,
                    &input,
                    1_000_000_007,
                    Mode::ExactIn,
                )
                .unwrap_or_else(|why| panic!("{name}, a flag of {flag}: {why}"));
                assert_eq!(
                    (paid, received),
                    (1_000_000_007, off(&input)),
                    "flag {flag}"
                );
                ran_all += 1;
            }
            // With the flag at 1 the same pool charges its creator's fee.
            let mut on = written.clone();
            write(&mut on, &key, AT_CREATOR_ON, &[1]);
            let charged = quote(
                &on,
                &*open(&on, &case),
                &token_0,
                1_000_000_007,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap()
            .amount;
            assert!(charged < off(&token_0), "side {side}");
        }
    }
    assert_eq!(ran_all, 24, "swaps the program ran at the trade fee alone");

    // A vault held by another: paid into, the program runs; paid out of,
    // the token program refuses.
    let holder = Refusal::Degenerate("a vault of the pool is not its authority's");
    let (mut ran_all, mut refused) = (0, 0);
    for (vault, into, out_of) in [
        (on_chain.token_0_vault, token_0, token_1),
        (on_chain.token_1_vault, token_1, token_0),
    ] {
        let mut written = fresh.clone();
        write(&mut written, &vault, AT_ACCOUNT_OWNER, ANOTHER.as_ref());
        let pool = open(&written, &case);
        for input in [token_0, token_1] {
            for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                assert_eq!(
                    quote(&written, &*pool, &input, amount, mode, Walk::WIDEST),
                    Err(holder.clone())
                );
            }
        }
        let (paid, received) =
            run_as_written(&case, &fresh, &written, &into, 1_000_000_007, Mode::ExactIn)
                .unwrap_or_else(|why| panic!("{name}, a vault held by another: {why}"));
        assert_eq!((paid, received), (1_000_000_007, off(&into)));
        ran_all += 1;
        refused_as_written(
            &format!("{name}, paid out of a vault held by another"),
            &case,
            &fresh,
            &written,
            &out_of,
            1_000_000_007,
            Mode::ExactIn,
            By::Code(TOKEN_PROGRAM, TOKEN_OWNER_MISMATCH),
        );
        refused += 1;
    }
    assert_eq!((ran_all, refused), (2, 2));
}

/// **A vault that is not the pool's side's is refused by both.** Either
/// vault of a recorded pool written frozen: the pool does not trade, and
/// the token program refuses the transfer. Written as a token account of
/// another mint: no quote, and the program refuses the leg, whose mint is
/// no longer the vault's.
#[test]
fn a_vault_that_is_frozen_or_of_another_mint_is_refused_by_both() {
    let mut refused = 0;
    for name in ["raydium-cpmm-sol-usdc", "raydium-cpmm-token-2022"] {
        let (case, fresh, token_0, token_1) = one(name);
        let on_chain = state(&fresh, &pool_of(&case));
        for (vault, token_program) in [
            (on_chain.token_0_vault, on_chain.token_0_program),
            (on_chain.token_1_vault, on_chain.token_1_program),
        ] {
            let mut frozen = fresh.clone();
            write(&mut frozen, &vault, AT_ACCOUNT_STATE, &[2]);
            let pool = open(&frozen, &case);
            for input in [token_0, token_1] {
                for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                    assert_eq!(
                        quote(&frozen, &*pool, &input, amount, mode, Walk::WIDEST),
                        Err(Refusal::Inactive("a vault of the pool is frozen")),
                        "{name}"
                    );
                    refused_as_written(
                        &format!("{name}, a frozen vault: {input}, {mode:?}"),
                        &case,
                        &fresh,
                        &frozen,
                        &input,
                        amount,
                        mode,
                        By::Code(token_program, TOKEN_FROZEN),
                    );
                    refused += 1;
                }
            }
            for mint in [
                if vault == on_chain.token_0_vault {
                    token_1
                } else {
                    token_0
                },
                ANOTHER,
            ] {
                let mut written = fresh.clone();
                write(&mut written, &vault, AT_ACCOUNT_MINT, mint.as_ref());
                let pool = open(&written, &case);
                for input in [token_0, token_1] {
                    for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                        assert_eq!(
                            quote(&written, &*pool, &input, amount, mode, Walk::WIDEST),
                            Err(Refusal::Degenerate(
                                "a vault of the pool is of another mint"
                            )),
                            "{name}"
                        );
                        refused_as_written(
                            &format!("{name}, a vault of another mint: {input}, {mode:?}"),
                            &case,
                            &fresh,
                            &written,
                            &input,
                            amount,
                            mode,
                            venue(NOT_THE_ADDRESS),
                        );
                        refused += 1;
                    }
                }
            }
        }
    }
    assert_eq!(refused, 48, "refused by both");
}

/// **Each account the leg names is the one the program takes.** The leg
/// of a recorded pool, with one of its accounts replaced by another of
/// the same kind, is refused, account by account: another authority,
/// another config, the vaults the other way round and one vault twice,
/// the mints the other way round, another observation account, the
/// trader's token accounts the other way round, and a signer that is not
/// the holder of the account the swap takes from.
#[test]
fn each_account_of_the_leg_is_the_one_the_program_takes() {
    let mut refused = 0;
    for name in ["raydium-cpmm-sol-usdc", "raydium-cpmm-token-2022"] {
        let (case, fresh, token_0, _) = one(name);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let pool = open(&fresh, &case);
        let (amount, pays) = priced(&fresh, &*pool, &token_0).unwrap();
        let req = request(&fresh, &*pool, &token_0, amount, pays, Mode::ExactIn);
        // The chain with the trader's two token accounts there, and a
        // second config and a second observation account: copies of the
        // pool's own at other addresses.
        let mut bench = fresh.clone();
        let trader = bench.trader;
        bench
            .fund(&trader, &token_0, &on_chain.token_0_program, amount)
            .unwrap();
        let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
        bench.create_token_accounts(&leg).unwrap();
        // The trader holds the output's token too: taken from that
        // account, it is the mint that stops the swap.
        bench
            .fund(
                &trader,
                &on_chain.token_1_mint,
                &on_chain.token_1_program,
                amount,
            )
            .unwrap();
        let (other_config, other_observation) = (wallet(100), wallet(101));
        for (copy, of) in [
            (other_config, on_chain.amm_config),
            (other_observation, on_chain.observation_key),
        ] {
            let account = bench.account(&of).unwrap();
            bench.svm.set_account(copy, account).unwrap();
        }
        // As built, alone, the leg runs.
        assert!(bench.clone().run_alone(&leg).is_ok(), "{name}");
        let metas = &leg.swap.accounts;
        let token_programs_differ = metas[8].pubkey != metas[9].pubkey;
        let mut with = |what: &str, change: &dyn Fn(&mut Vec<dad_venue::AccountMeta>), by: By| {
            let mut changed = leg.clone();
            change(&mut changed.swap.accounts);
            let why = bench
                .clone()
                .run_alone(&changed)
                .err()
                .unwrap_or_else(|| panic!("{name}, {what}: the program ran it"));
            by.holds(&format!("{name}, {what}"), &why);
            refused += 1;
        };
        with(
            "another authority",
            &|metas| metas[1].pubkey = ANOTHER,
            venue(NOT_THE_SEEDS),
        );
        with(
            "another config",
            &|metas| metas[2].pubkey = other_config,
            venue(NOT_THE_ADDRESS),
        );
        // Taken from the trader's account of the other token: the token
        // program refuses it for its mint, or, where that account is the
        // other token program's, as none of its own.
        with(
            "the trader's accounts the other way round",
            &|metas| metas.swap(4, 5),
            if token_programs_differ {
                By::Runtime(", IncorrectProgramId) | ")
            } else {
                By::Code(on_chain.token_0_program, TOKEN_MINT_MISMATCH)
            },
        );
        with(
            "the vaults the other way round",
            &|metas| metas.swap(6, 7),
            venue(NOT_THE_ADDRESS),
        );
        // One vault twice: the framework refuses an account named
        // writable twice before the program looks at the pair.
        with(
            "the input's vault twice",
            &|metas| metas[7].pubkey = metas[6].pubkey,
            venue(WRITABLE_TWICE),
        );
        with(
            "the output's vault twice",
            &|metas| metas[6].pubkey = metas[7].pubkey,
            venue(WRITABLE_TWICE),
        );
        with(
            "the mints the other way round",
            &|metas| metas.swap(10, 11),
            venue(NOT_THE_ADDRESS),
        );
        with(
            "another observation account",
            &|metas| metas[12].pubkey = other_observation,
            venue(NOT_THE_ADDRESS),
        );
        with(
            "an observation account that is not on chain",
            &|metas| metas[12].pubkey = wallet(102),
            venue(OTHER_OWNER),
        );
        if token_programs_differ {
            with(
                "the token programs the other way round",
                &|metas| metas.swap(8, 9),
                By::Runtime(", InvalidAccountData) | "),
            );
        }
        // Another signer than the holder of the account the swap takes
        // from: the token program refuses the transfer.
        let mut paid_by_another = bench.clone();
        paid_by_another.payer = wallet(3);
        let mut changed = leg.clone();
        changed.swap.accounts[0].pubkey = wallet(3);
        let why = paid_by_another
            .run_alone(&changed)
            .err()
            .unwrap_or_else(|| panic!("{name}: another signer took the trader's tokens"));
        By::Code(on_chain.token_0_program, TOKEN_OWNER_MISMATCH)
            .holds(&format!("{name}, another signer"), &why);
        refused += 1;
    }
    assert_eq!(refused, 21, "legs refused with one account replaced");
}

/// **What a mint withholds is priced at the schedule of the clock's
/// epoch, with its maximum.** The recorded pool's token 0 withholds 3% of
/// every transfer, on the way in and on the way out. Its two schedules
/// are written: a newer one from the next epoch, from this one and from
/// the last; a maximum under the fee, and at it to the atom; and the
/// whole rate with a maximum. Each way and in each mode the swaps pay the
/// quote to the atom, and the program's event states what the mint
/// withheld of each transfer as the module took it. A mint that
/// withholds all of a transfer leaves nothing to swap: no quote, and the
/// program refuses.
#[test]
fn a_mints_transfer_fee_is_the_one_of_the_clocks_epoch_with_its_maximum() {
    let name = "raydium-cpmm-transfer-fee";
    let (case, fresh, token_0, token_1) = one(name);
    let on_chain = state(&fresh, &pool_of(&case));
    assert_eq!(
        (on_chain.token_0_program, on_chain.token_1_program),
        (TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
    );
    let epoch = fresh.clock().epoch;
    let most = u64::MAX;
    // What the mint withholds of `amount` at `bps`, under `maximum`.
    let withheld = |amount: u64, bps: u16, maximum: u64| {
        ((u128::from(amount) * u128::from(bps)).div_ceil(10_000) as u64).min(maximum)
    };
    let (mut ran_all, mut refused) = (0, 0);
    for (older, newer, (bps, maximum)) in [
        // 1% until the next epoch, 7% from it; from this one; from the
        // last one.
        ((0, most, 100u16), (epoch + 1, most, 700u16), (100u16, most)),
        ((0, most, 100), (epoch, most, 700), (700, most)),
        ((0, most, 100), (epoch - 1, most, 700), (700, most)),
        // The older schedule's own epoch is not read: only the newer's.
        ((epoch + 5, most, 100), (epoch + 9, most, 700), (100, most)),
        // A maximum: of 1,000,000,000 sent at 3%, 30,000,000 would be
        // withheld.
        ((0, most, 300), (0, 1_000, 300), (300, 1_000)),
        ((0, most, 300), (0, 30_000_000, 300), (300, 30_000_000)),
        ((0, most, 300), (0, 29_999_999, 300), (300, 29_999_999)),
        // The whole rate, with a maximum.
        ((0, most, 300), (0, 5_000, 10_000), (10_000, 5_000)),
        // No rate, and a rate with no maximum to withhold.
        ((0, most, 300), (0, most, 0), (0, most)),
        ((0, most, 300), (0, 0, 300), (300, 0)),
    ] {
        let mut written = fresh.clone();
        write_transfer_fee(&mut written, &token_0, older, newer);
        let what = format!("{name}, {older:?} then {newer:?}");
        // Token 0 in: the pool prices what arrives. Token 1 in: the
        // trader receives what is left of what the pool sends.
        let amount = 1_000_000_000u64;
        let mut bench = written.clone();
        let done = held(&what, &case, &mut bench, &token_0, amount, Mode::ExactIn);
        assert_eq!(
            (
                done.event.input_transfer_fee,
                done.event.output_transfer_fee
            ),
            (withheld(amount, bps, maximum), 0),
            "{what}: in"
        );
        let mut bench = written.clone();
        let out = held(&what, &case, &mut bench, &token_1, amount, Mode::ExactIn);
        assert_eq!(
            (out.event.input_transfer_fee, out.event.output_transfer_fee),
            (0, withheld(out.priced.output, bps, maximum)),
            "{what}: out"
        );
        // Pinned: the least sent of which the amount is left.
        let mut bench = written.clone();
        let pinned = held(
            &what,
            &case,
            &mut bench,
            &token_1,
            out.received,
            Mode::ExactOut,
        );
        assert_eq!(
            pinned.priced.output - pinned.received,
            withheld(pinned.priced.output, bps, maximum),
            "{what}: pinned, out"
        );
        let mut bench = written.clone();
        let pinned = held(
            &what,
            &case,
            &mut bench,
            &token_0,
            done.received,
            Mode::ExactOut,
        );
        assert_eq!(
            pinned.paid - pinned.priced.input,
            withheld(pinned.paid, bps, maximum),
            "{what}: pinned, in"
        );
        ran_all += 4;
    }
    // A mint that withholds all of every transfer.
    let mut all = fresh.clone();
    write_transfer_fee(&mut all, &token_0, (0, most, 10_000), (0, most, 10_000));
    let pool = open(&all, &case);
    for input in [token_0, token_1] {
        assert_eq!(
            quote(
                &all,
                &*pool,
                &input,
                1_000_000_000,
                Mode::ExactIn,
                Walk::WIDEST
            ),
            Err(Refusal::NoDepth)
        );
        refused_as_written(
            &format!("{name}, a mint that withholds all: {input}"),
            &case,
            &fresh,
            &all,
            &input,
            1_000_000_000,
            Mode::ExactIn,
            venue(NOT_MORE_THAN_NOTHING),
        );
        refused += 1;
    }
    assert_eq!((ran_all, refused), (40, 2), "swaps, and refused by both");

    // Both mints withhold: each on its own transfer, each way and in each
    // mode, and with each mint's fee moved at the next epoch.
    let name = "raydium-cpmm-transfer-fee-both";
    let (case, fresh, token_0, token_1) = one(name);
    let mut ran_all = each_way(name, &case, &fresh);
    let epoch = fresh.clock().epoch;
    let mut written = fresh.clone();
    write_transfer_fee(
        &mut written,
        &token_0,
        (0, most, 300),
        (epoch + 1, most, 900),
    );
    write_transfer_fee(&mut written, &token_1, (0, most, 50), (epoch + 1, 77, 50));
    ran_all += each_way(name, &case, &written);
    set_epoch(&mut written, epoch + 1);
    ran_all += each_way(name, &case, &written);
    let mut bench = written.clone();
    let done = held(
        name,
        &case,
        &mut bench,
        &token_0,
        1_000_000_000,
        Mode::ExactIn,
    );
    assert_eq!(
        (
            done.event.input_transfer_fee,
            done.event.output_transfer_fee
        ),
        (90_000_000, 77)
    );
    assert_eq!(ran_all, 12);
}

/// **A mint that stops a transfer stops the pool.** The recorded pool's
/// token 0 carries the extensions by which its issuer can pause it or
/// have its transfers call a program, both off at the slot recorded.
/// Written paused: no quote, and the Token-2022 program refuses the
/// transfer. Written to call a program on transfer: the module does not
/// price it, and the program's transfer, which names none of what such a
/// call needs, is refused. As recorded the pool trades, each way. And the
/// mint under Token-2022 of another recorded pool, one the module does
/// not read again at a quote as recorded, written not to transfer, with
/// the vault's mark of it: no quote, and Token-2022 refuses the transfer
/// each way (`NonTransferable`).
#[test]
fn a_mint_that_stops_a_transfer_stops_the_pool() {
    let name = "raydium-cpmm-guarded-mint";
    let (case, fresh, token_0, token_1) = one(name);
    let mint = fresh.account(&token_0).unwrap().data;
    let (pausable, hook) = (
        extension_at(&mint, 26).expect("a pausable mint"),
        extension_at(&mint, 14).expect("a mint with a transfer hook"),
    );
    assert_eq!(mint[pausable + 32], 0, "{name}: paused as recorded");
    assert_eq!(
        mint[hook + 32..hook + 64],
        [0; 32],
        "{name}: a hook as recorded"
    );
    assert_eq!(each_way(name, &case, &fresh), 4);
    let mut refused = 0;
    let mut paused = fresh.clone();
    write(&mut paused, &token_0, pausable + 32, &[1]);
    let mut hooked = fresh.clone();
    write(&mut hooked, &token_0, hook + 32, ANOTHER.as_ref());
    for (written, answer, by) in [
        (
            &paused,
            Refusal::Inactive("a mint of the pool is paused"),
            // `MintPaused`.
            By::Code(TOKEN_2022_PROGRAM, 67),
        ),
        (
            &hooked,
            Refusal::Unsupported(
                "a mint of the pool calls a program on transfer, or does not transfer",
            ),
            By::Runtime("InstructionError("),
        ),
    ] {
        // The pool opened before the mint changed answers with the mint
        // as it is now: it reads it at every quote.
        for pool in [open(&fresh, &case), open(written, &case)] {
            for input in [token_0, token_1] {
                for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                    assert_eq!(
                        quote(written, &*pool, &input, amount, mode, Walk::WIDEST),
                        Err(answer.clone()),
                        "{name}"
                    );
                }
            }
        }
        for input in [token_0, token_1] {
            let why = refused_as_written(
                &format!("{name}: {input}"),
                &case,
                &fresh,
                written,
                &input,
                1_000_000,
                Mode::ExactIn,
                by,
            );
            println!("{name}: {input}: refused by both ({why})");
            refused += 1;
        }
    }
    assert_eq!(refused, 4);

    // A mint written not to transfer, on a pool whose mint under
    // Token-2022 can neither pause, nor call a program, nor withhold as
    // recorded. A mint is made so when it is created and never after, and
    // every account of it, the pool's vault among them, is made with the
    // account's mark of it: the pool opened on it has no quote, and
    // Token-2022 refuses the transfer, in and out.
    let name = "raydium-cpmm-token-2022";
    let (case, fresh, token_0, token_1) = one(name);
    let mut extensions = extensions_of(&fresh.account(&token_0).unwrap().data);
    assert!(
        extensions
            .iter()
            .all(|(kind, _)| ![1, 9, 14, 26].contains(kind)),
        "{name}: a mint that transfers as recorded"
    );
    extensions.push((9, Vec::new()));
    let mut bound = fresh.clone();
    write_extensions(&mut bound, &token_0, &extensions);
    let vault = state(&fresh, &pool_of(&case)).token_0_vault;
    let mut account = bound.account(&vault).unwrap();
    if account.data.len() == 165 {
        // An account of no extension yet: the byte that says "account"
        // first.
        account.data.push(2);
        bound.svm.set_account(vault, account).unwrap();
    }
    let mut marked = extensions_of(&bound.account(&vault).unwrap().data);
    marked.push((13, Vec::new()));
    write_extensions(&mut bound, &vault, &marked);
    let pool = open(&bound, &case);
    for input in [token_0, token_1] {
        for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
            assert_eq!(
                quote(&bound, &*pool, &input, amount, mode, Walk::WIDEST),
                Err(Refusal::Unsupported(
                    "a mint of the pool calls a program on transfer, or does not transfer",
                )),
                "{name}"
            );
        }
    }
    for input in [token_0, token_1] {
        let why = refused_as_written(
            &format!("{name}: {input}"),
            &case,
            &fresh,
            &bound,
            &input,
            1_000_000,
            Mode::ExactIn,
            // `NonTransferable`.
            By::Code(TOKEN_2022_PROGRAM, 37),
        );
        println!("{name}: {input}: not transferable, refused by both ({why})");
        refused += 1;
    }
    assert_eq!(refused, 6);
}

/// **The largest input a vault can take is priced and paid**, and one
/// atom more has no price. A vault of the recorded pool, under
/// Token-2022, is written to hold all but a billion atoms of the most a
/// balance can be. A swap whose input brings it to that is priced, and
/// the program pays the quote to the atom; one atom more would carry it
/// past, and the Token-2022 program refuses the transfer. Under the
/// token program the same holds for the module, and the build of that
/// program the cases run lets the balance wrap: the bench runs what the
/// module refuses, and what no wallet can send on a chain, where a
/// mint's balances add up to its supply.
#[test]
fn the_largest_input_a_vault_can_take_is_priced_and_paid() {
    let name = "raydium-cpmm-token-2022";
    let (case, fresh, token_0, token_1) = one(name);
    let on_chain = state(&fresh, &pool_of(&case));
    assert_eq!(
        (on_chain.token_0_program, on_chain.token_1_program),
        (TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
    );
    let room = 1_000_000_000u64;
    for (input, vault, wraps) in [
        (token_0, on_chain.token_0_vault, false),
        (token_1, on_chain.token_1_vault, true),
    ] {
        let mut near = fresh.clone();
        write(
            &mut near,
            &vault,
            AT_ACCOUNT_AMOUNT,
            &(u64::MAX - room).to_le_bytes(),
        );
        let mut bench = near.clone();
        held(name, &case, &mut bench, &input, room, Mode::ExactIn);
        assert_eq!(balance(&bench, &vault), u64::MAX, "{name}");
        let pool = open(&near, &case);
        assert_eq!(
            quote(&near, &*pool, &input, room + 1, Mode::ExactIn, Walk::WIDEST),
            Err(Refusal::NoDepth)
        );
        let ran = run_as_written(&case, &fresh, &near, &input, room + 1, Mode::ExactIn);
        if wraps {
            assert!(ran.is_ok(), "{name}: the token program refused the wrap");
        } else {
            // `Overflow`.
            By::Code(TOKEN_2022_PROGRAM, 14).holds(name, &ran.unwrap_err());
        }
        // Pinned: the largest output whose cost the vault takes is
        // priced and paid, and the next one has no price.
        let paid = quote(&near, &*pool, &input, room, Mode::ExactIn, Walk::WIDEST)
            .unwrap()
            .amount;
        let mut want = paid;
        while quote(
            &near,
            &*pool,
            &input,
            want + 1,
            Mode::ExactOut,
            Walk::WIDEST,
        )
        .is_ok()
        {
            want += 1;
        }
        let mut bench = near.clone();
        let done = held(name, &case, &mut bench, &input, want, Mode::ExactOut);
        assert!(done.paid <= room, "{name}");
        assert_eq!(
            quote(
                &near,
                &*pool,
                &input,
                want + 1,
                Mode::ExactOut,
                Walk::WIDEST
            ),
            Err(Refusal::NoDepth)
        );
    }
}

/// **A pool followed swap by swap is priced on what the swap before
/// left**: its vaults moved, and the fees it owes grown by the swap's.
/// Six swaps one after the other, both ways and in both modes, on pools
/// that owe a creator's fee on either side and through a mint that
/// withholds: the pool is opened again from the one before it at every
/// write, answers as one opened from nothing, and each swap pays its
/// quote to the atom on the reserves the program states.
#[test]
fn a_pool_is_followed_swap_by_swap() {
    let mut ran_all = 0;
    for name in [
        "raydium-cpmm-sol-usdc",
        "raydium-cpmm-creator-token-0",
        "raydium-cpmm-creator-token-1",
        "raydium-cpmm-creator-both",
        "raydium-cpmm-transfer-fee-both",
        "raydium-cpmm-fees-owed",
    ] {
        let (case, fresh, token_0, token_1) = one(name);
        let mut bench = fresh.clone();
        let mut pool = open(&bench, &case);
        let mut last = None;
        for (i, (input, mode)) in [
            (token_1, Mode::ExactIn),
            (token_1, Mode::ExactIn),
            (token_0, Mode::ExactIn),
            (token_1, Mode::ExactOut),
            (token_0, Mode::ExactOut),
            (token_0, Mode::ExactIn),
        ]
        .into_iter()
        .enumerate()
        {
            let (amount, pays) = priced(&bench, &*pool, &input)
                .unwrap_or_else(|| panic!("{name}: no swap of {input} has a price"));
            let amount = match mode {
                Mode::ExactIn => amount * (i as u64 + 1),
                Mode::ExactOut => pays,
            };
            let quoted = quote(&bench, &*pool, &input, amount, mode, Walk::WIDEST);
            assert_eq!(
                quoted,
                quote(
                    &bench,
                    &*open(&bench, &case),
                    &input,
                    amount,
                    mode,
                    Walk::WIDEST
                ),
                "{name}: opened again and opened from nothing"
            );
            assert_ne!(Some(quoted.clone()), last, "{name}: the price moved");
            last = Some(quoted);
            // After the first swap each way the wallet's two token
            // accounts are there: the leg goes alone.
            let done = held_on(name, &case, &mut bench, &*pool, &input, amount, mode, i > 0);
            assert!(done.within_the_limit, "{name}: swap {i}");
            pool = pool
                .reopen(&bench.chain())
                .expect("the module opens a pool again")
                .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 36);
}

/// **What an amount is worth before a swap moves the pool is the price
/// the program's own swaps come to as they shrink.** On every recorded
/// pool, each way, for amounts from a tenth of what the pool holds down
/// to a millionth of it: the program pays no more than the spot answer
/// for the amount, and pays less by the amount's own share of the
/// reserve, `in / (R_in + in)` of the answer, and the atoms a swap
/// rounds; pinned, the output the swap paid takes no less than the
/// answer for it. The rate itself is held to what the program states:
/// the two reserves of its event, and the fees it says it charged, are
/// the ones the answer is worked from.
#[test]
fn the_spot_answer_is_the_price_small_swaps_come_to() {
    let (mut ran_all, mut nearest_worst, mut withheld) = (0u32, 0u128, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let pool = typed(&fresh, &case);
        let reserves = pool.tracked_reserves(&fresh.chain()).unwrap();
        for (input, reserve_in, reserve_out) in [
            (token_0, reserves.token_0, reserves.token_1),
            (token_1, reserves.token_1, reserves.token_0),
        ] {
            let chain = fresh.chain();
            let clock = fresh.clock();
            let rates = pool.rates(&input, &chain).unwrap();
            let mut nearest = u128::MAX;
            for share in [10u64, 100, 1_000, 10_000, 100_000, 1_000_000] {
                let amount = reserve_in / share;
                let what = format!("{name}: {amount} of {input}");
                let Ok(quoted) =
                    pool.quote(&query(&chain, &clock, &input, amount.max(1), Mode::ExactIn))
                else {
                    continue;
                };
                let amount = amount.max(1);
                let worth = pool
                    .at_spot(&query(&chain, &clock, &input, amount, Mode::ExactIn))
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                assert!(
                    quoted.amount <= worth,
                    "{what}: quoted {}, worth {worth}",
                    quoted.amount
                );
                let mut bench = fresh.clone();
                let done = held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
                // The rate, from what the program states: its two
                // reserves, and the rates its fees are of.
                assert_eq!(
                    (
                        done.event.input_vault_before,
                        done.event.output_vault_before
                    ),
                    (reserve_in, reserve_out),
                    "{what}"
                );
                let moves_whole =
                    done.event.input_transfer_fee + done.event.output_transfer_fee == 0;
                if moves_whole {
                    assert_eq!(
                        Some(worth),
                        price::at_spot(amount, reserve_in, reserve_out, &rates, true),
                        "{what}"
                    );
                } else {
                    // Across a mint that withholds: what arrived at the
                    // rate, less what the mint withholds of that.
                    let at_rate = price::at_spot(
                        done.event.input_amount,
                        reserve_in,
                        reserve_out,
                        &rates,
                        true,
                    )
                    .unwrap();
                    assert!(worth <= at_rate, "{what}");
                    withheld += 1;
                }
                // What the program paid less than the answer: the
                // amount's share of the reserve, and the atoms a swap
                // rounds (under an atom of the input, worth `R_out /
                // R_in` atoms of the output, for each fee rounded up; an
                // atom for the curve, for the creator's fee and for the
                // answer; and what a mint's own rounding adds).
                let short = u128::from(worth - done.received);
                let moved = (u128::from(worth) * u128::from(amount))
                    .div_ceil(u128::from(reserve_in) + u128::from(amount));
                let atoms = 2 * (u128::from(reserve_out) / u128::from(reserve_in) + 1) + 6;
                assert!(
                    short <= moved + atoms,
                    "{what}: {short} short, {moved} moved, {atoms} atoms"
                );
                nearest = nearest.min(short.saturating_sub(atoms));
                // Pinned, the output costs no less than at the rate.
                let cost = pool
                    .at_spot(&query(
                        &chain,
                        &clock,
                        &input,
                        done.received,
                        Mode::ExactOut,
                    ))
                    .unwrap();
                let mut bench = fresh.clone();
                let pinned = held(
                    &name,
                    &case,
                    &mut bench,
                    &input,
                    done.received,
                    Mode::ExactOut,
                );
                assert!(
                    pinned.paid >= cost,
                    "{what}: took {}, costs {cost}",
                    pinned.paid
                );
                assert!(pinned.paid <= amount, "{what}");
                ran_all += 2;
            }
            if nearest != u128::MAX {
                nearest_worst = nearest_worst.max(nearest);
            }
        }
    }
    println!("the nearest swap of each way was short of its answer by {nearest_worst} atoms at most, its rounding apart");
    assert_eq!(
        (ran_all, withheld),
        (534, 48),
        "swaps held to the spot answer, and the ones across a mint that withholds"
    );
}

/// **The module registers beside the others**, and a pool's account, and
/// a config's, is told for what it is by this module alone.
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
    let (_, case, fresh) = recorded("raydium-cpmm-sol-usdc").remove(0);
    let key = pool_of(&case);
    for (account, role) in [
        (key, Role::Pool),
        (state(&fresh, &key).amm_config, Role::Config),
    ] {
        let account = &case.accounts[&account];
        let roles: Vec<(Address, Role)> = registry
            .roles(&account.owner, &account.data)
            .map(|(venue, role)| (venue.info().program, role))
            .collect();
        assert_eq!(roles, [(program::PROGRAM, role)]);
    }
    assert!(std::ptr::eq(
        registry.by_program(&program::PROGRAM).unwrap().info(),
        MODULE.info()
    ));
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// and `dad-tx` declare them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    // The builds the cases ran, of the venue's program.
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
    assert_eq!(images, 104, "images held to the chain's");
    // And the other way: a build the module says it was proved against is
    // one a case ran.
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

/// **What a router can derive of a pool, and what it cannot.** A pool's
/// address is the program's for its config and its two mints, the lower
/// first: every recorded pool is at it. So are its two vaults, of the
/// pool and each mint, and its observation account, of the pool: the
/// module derives none of them and reads them from the pool's account.
/// And every recorded config is at the address of its own index. A coin
/// alone gives no pool the module derives, and the pools a launch curve's
/// migration makes of it as the coin's successors: every recorded pool
/// under one of the configs those are named with that has a side in
/// wrapped SOL or USDC is a successor of its other mint, and no other
/// pool of either mint; any other, and a pool whose creator signed for
/// another address, is found by its account alone.
#[test]
fn a_pools_address_is_of_its_config_and_its_two_mints() {
    let mut configs = std::collections::BTreeSet::new();
    let (mut pools_at, mut derived) = (0, 0);
    for (name, case, fresh, token_0, token_1) in pools() {
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        for (first, second) in [(token_0, token_1), (token_1, token_0)] {
            assert_eq!(
                program::pool(&on_chain.amm_config, &first, &second),
                Some(key),
                "{name}"
            );
        }
        assert!(
            token_0.as_ref() < token_1.as_ref(),
            "{name}: the lower first"
        );
        assert_eq!(
            (
                program::vault(&key, &token_0),
                program::vault(&key, &token_1),
                program::observation(&key)
            ),
            (
                Some(on_chain.token_0_vault),
                Some(on_chain.token_1_vault),
                Some(on_chain.observation_key)
            ),
            "{name}"
        );
        let config = fresh.account(&on_chain.amm_config).unwrap().data;
        let index = u16::from_le_bytes(config[10..12].try_into().unwrap());
        assert_eq!(
            program::amm_config(index),
            Some(on_chain.amm_config),
            "{name}"
        );
        configs.insert(index);
        let mints = [token_0, token_1];
        assert!(mints.iter().all(|mint| MODULE.derive(mint).is_empty()));
        let from: Vec<Address> = mints
            .into_iter()
            .filter(|mint| MODULE.successors(mint).iter().any(|c| c.pool == key))
            .collect();
        let quoted: Vec<Address> = mints
            .into_iter()
            .filter(|mint| {
                program::DERIVED_QUOTES
                    .iter()
                    .any(|quote| quote != mint && mints.contains(quote))
            })
            .collect();
        if program::MIGRATION_CONFIGS.contains(&on_chain.amm_config) && !quoted.is_empty() {
            assert_eq!(from, quoted, "{name}");
            derived += 1;
        } else {
            assert_eq!(from, [], "{name}");
        }
        pools_at += 1;
    }
    println!("configs of the recorded pools: {configs:?}");
    assert_eq!(
        (pools_at, configs.len(), derived),
        (26, 15, 4),
        "pools, the configs they are on, pools that are a mint's successors"
    );
}

/// **The pool a launch curve migrates into is found from its coin alone**,
/// as the coin's successor (`Venue::successors`; the module derives no
/// pool of a coin). The configs those are named with are the ones the
/// platforms of Raydium LaunchLab's recorded curves name, each the
/// program's account where a case holds it. Each recorded curve names
/// its successor (`LaunchLabPool::successor`), the pool of its two mints
/// under its platform's config, whether it migrated or not. Where the
/// curve is quoted in wrapped SOL or USDC this module names that address
/// from the coin alone; where it migrated, it opens the pool found from
/// the coin, from the accounts the case recorded, and not found from a
/// mint that is not the pool's. A curve quoted in another token migrates
/// into the pool of the coin and that token, which the coin alone does
/// not give: it is found by its account, as before.
#[test]
fn the_pool_a_migration_makes_is_its_coins_successor() {
    use dad_venue_raydium_launchlab::LaunchLabPool;
    let curves = dad_venue_raydium_launchlab::MODULE.info();
    let mut named = std::collections::BTreeSet::new();
    let (mut derived, mut opened, mut other, mut held) = (0, 0, 0, 0);
    for (name, case, fresh) in dad_conformance::proof::each_recorded("raydium-launchlab-") {
        let curve = case
            .accounts
            .iter()
            .find(|(_, a)| curves.role(&a.owner, &a.data) == Some(Role::Pool))
            .map(|(key, _)| *key)
            .unwrap_or_else(|| panic!("{name}: no curve"));
        let own = LaunchLabPool::at(curve, &fresh.chain()).unwrap();
        let config = own.platform().cpswap_config;
        assert!(
            program::MIGRATION_CONFIGS.contains(&config),
            "{name}: {config} is not derived with"
        );
        named.insert(config);
        // The program's config, where the case holds it.
        if let Some(account) = case.accounts.get(&config) {
            assert_eq!(account.owner, program::PROGRAM, "{name}: {config}");
            assert!(AmmConfig::decode(&account.data).is_some(), "{name}");
            held += 1;
        }
        let (owner, successor) = own.successor().unwrap();
        assert_eq!(owner, program::PROGRAM, "{name}");
        let (coin, quote_mint) = (own.pair().base.mint, own.pair().quote.mint);
        assert_eq!(
            program::pool(&config, &coin, &quote_mint),
            Some(successor),
            "{name}"
        );
        assert!(MODULE.derive(&coin).is_empty(), "{name}");
        let candidates = MODULE.successors(&coin);
        assert_eq!(candidates.len(), 6, "{name}");
        assert!(candidates.iter().all(|c| c.mint == Some(coin)), "{name}");
        let found = candidates.iter().find(|c| c.pool == successor);
        if !program::DERIVED_QUOTES.contains(&quote_mint) {
            assert_eq!(found, None, "{name}");
            other += 1;
            continue;
        }
        let found = found.unwrap_or_else(|| panic!("{name}: {successor} is not derived"));
        derived += 1;
        if own.state().status != 2 {
            continue;
        }
        let pool = MODULE
            .open(found, &fresh.chain())
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
        assert_eq!(pool.key(), successor, "{name}");
        assert!(
            pool.pair().has(&coin) && pool.pair().has(&quote_mint),
            "{name}"
        );
        let stranger = program::DERIVED_QUOTES
            .into_iter()
            .find(|mint| *mint != quote_mint)
            .unwrap();
        assert_eq!(
            MODULE
                .open(&Candidate::of_mint(successor, stranger), &fresh.chain())
                .err(),
            Some(Refusal::Degenerate(
                "the pool is not of the mint it was found from"
            )),
            "{name}"
        );
        opened += 1;
    }
    // Every config derived with is one a recorded platform names.
    assert_eq!(named.len(), program::MIGRATION_CONFIGS.len());
    assert_eq!(
        (derived, opened, other, held),
        (6, 1, 5, 2),
        "curves whose pool is their coin's successor, of them migrated and opened, curves \
         quoted in another token, configs held to the chain"
    );
}

/// The extensions of a Token-2022 mint, in the order they are written:
/// each a type and its value.
fn extensions_of(mint: &[u8]) -> Vec<(u16, Vec<u8>)> {
    let mut out = Vec::new();
    let mut at = 166;
    while at + 4 <= mint.len() {
        let kind = u16::from_le_bytes(mint[at..at + 2].try_into().unwrap());
        let len = usize::from(u16::from_le_bytes(mint[at + 2..at + 4].try_into().unwrap()));
        if kind == 0 {
            break;
        }
        out.push((kind, mint[at + 4..at + 4 + len].to_vec()));
        at += 4 + len;
    }
    out
}

/// Writes a Token-2022 mint with these extensions after its first 166
/// bytes.
fn write_extensions(bench: &mut Bench, mint: &Address, extensions: &[(u16, Vec<u8>)]) {
    let mut account = bench.account(mint).unwrap();
    account.data.truncate(166);
    for (kind, value) in extensions {
        account.data.extend_from_slice(&kind.to_le_bytes());
        account
            .data
            .extend_from_slice(&(value.len() as u16).to_le_bytes());
        account.data.extend_from_slice(value);
    }
    account.lamports = account.lamports.max(1_000_000_000);
    bench.svm.set_account(*mint, account).unwrap();
}

/// Extensions a mint can carry that change nothing of a transfer as
/// they are written here, each at the length of its type: a close
/// authority, an interest rate, a permanent delegate, a group and a
/// member pointer, a scaled amount, a default state of initialized, a
/// pause switch that is off, a hook with no program, the confidential
/// transfer's two, a group, a member, a confidential mint and burn, a
/// permissioned burn.
fn quiet_extensions() -> Vec<(u16, Vec<u8>)> {
    vec![
        (3, vec![0; 32]),
        (10, vec![0; 52]),
        (12, vec![0; 32]),
        (20, vec![0; 64]),
        (22, vec![0; 64]),
        (25, vec![0; 56]),
        (6, vec![1]),
        (26, vec![0; 33]),
        (14, vec![0; 64]),
        (4, vec![0; 65]),
        (16, vec![0; 129]),
        (21, vec![0; 80]),
        (23, vec![0; 72]),
        (24, vec![0; 97]),
        (28, vec![0; 32]),
    ]
}

/// What the swaps of a pool burnt: the least, the most, and how many.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Burnt {
    least: u64,
    most: u64,
    swaps: u32,
    declared: u32,
}

/// **What the model declares for a pool, spelled here from its two
/// mints**: 25,500 units, and for each side under Token-2022 3,000 more,
/// 270 for each extension of its mint, 1,700 where one of them is a
/// transfer fee, and 125 for each extension a wallet can give its own
/// account of the mint: two, and one more for each of the mint's that
/// lets an account take its confidential state or fees (types 4 and 16).
fn declared_for(bench: &Bench, on_chain: &PoolState) -> u32 {
    let side = |mint: &Address, token_program: &Address| {
        if *token_program == TOKEN_PROGRAM {
            return 0;
        }
        let extensions = extensions_of(&bench.account(mint).unwrap().data);
        let withholds = extensions.iter().any(|(kind, _)| *kind == 1);
        let the_wallets = 2 + extensions
            .iter()
            .filter(|(kind, _)| *kind == 4 || *kind == 16)
            .count() as u32;
        3_000
            + 270 * extensions.len() as u32
            + if withholds { 1_700 } else { 0 }
            + 125 * the_wallets
    };
    25_500
        + side(&on_chain.token_0_mint, &on_chain.token_0_program)
        + side(&on_chain.token_1_mint, &on_chain.token_1_program)
}

/// **Swaps each way and in each mode on `bench`, sent alone, each held
/// to its quote and to its leg's number**: three sizes of the input and
/// the outputs they pay, pinned. What they burnt.
fn burnt_on(name: &str, case: &Case, bench: &Bench) -> Burnt {
    let pool = open(bench, case);
    let on_chain = state(bench, &pool_of(case));
    let mut burnt = Burnt {
        least: u64::MAX,
        most: 0,
        swaps: 0,
        declared: declared(bench, case),
    };
    assert_eq!(burnt.declared, declared_for(bench, &on_chain), "{name}");
    for input in [on_chain.token_0_mint, on_chain.token_1_mint] {
        for amount in [1_000_000u64, 1_000_000_000, 50_000_000_000] {
            let Ok(quoted) = quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            for (mode, amount) in [(Mode::ExactIn, amount), (Mode::ExactOut, quoted.amount)] {
                let mut bench = bench.clone();
                let done = held_on(name, case, &mut bench, &*pool, &input, amount, mode, true);
                assert!(done.within_the_limit, "{name}: alone, and past its limit");
                assert_eq!(done.declared, burnt.declared, "{name}");
                burnt.least = burnt.least.min(done.units);
                burnt.most = burnt.most.max(done.units);
                burnt.swaps += 1;
            }
        }
    }
    burnt
}

/// What the swaps of a proof burnt against their legs' numbers.
struct Margins {
    swaps: u32,
    /// How far under its number the swap furthest under it burnt, and
    /// the nearest, in thousandths of the number.
    furthest_under: u64,
    closest: u64,
}

impl Default for Margins {
    fn default() -> Margins {
        Margins {
            swaps: 0,
            furthest_under: 0,
            closest: u64::MAX,
        }
    }
}

impl Margins {
    /// Holds the swaps of one pool to their number: none burnt more.
    fn note(&mut self, name: &str, burnt: Burnt) {
        assert!(burnt.swaps > 0, "{name}: no swap ran");
        assert!(
            burnt.most <= u64::from(burnt.declared),
            "{name}: burnt {} of the {} declared",
            burnt.most,
            burnt.declared
        );
        self.swaps += burnt.swaps;
        let under =
            |units: u64| (u64::from(burnt.declared) - units) * 1_000 / u64::from(burnt.declared);
        self.furthest_under = self.furthest_under.max(under(burnt.least));
        self.closest = self.closest.min(under(burnt.most));
        println!(
            "{name}: burnt {} to {} of {} declared, {} swaps",
            burnt.least, burnt.most, burnt.declared, burnt.swaps
        );
    }
}

/// **A leg declares what its swap burns**: no swap burns more than its
/// leg's number, and the number is the model's, by what the pool's two
/// mints are.
///
/// What moves the burn is measured on the program, on every recorded
/// pool and on states written over them:
///
/// - the amount, the way, the mode, the config's rates and the creator's
///   side: a few hundred units between them, on a pool of two mints of
///   the token program;
/// - the clock: a swap in the second of the last one, a second after it,
///   under and at the fifteen seconds after which the program writes a
///   new observation, an hour on; and an observation account never
///   written, and one at its last place, written;
/// - the wallet: nothing the program derives is the wallet's, and
///   between the bench's eight, each trading for itself and for another,
///   a pool's burn moves by a few tens of units;
/// - a mint under Token-2022: its transfer, a transfer fee where it
///   carries one, and each extension it carries, written here up to
///   fifteen more than the recorded mints have, before the mint's own and
///   after them.
#[test]
fn a_leg_declares_what_its_swap_burns() {
    let mut plain = (u64::MAX, 0u64);
    let (mut by_wallets, mut widest) = (0u32, 0u64);
    let mut margins = Margins::default();
    for (name, case, fresh, token_0, token_1) in pools() {
        let on_chain = state(&fresh, &pool_of(&case));
        let both_plain =
            (on_chain.token_0_program, on_chain.token_1_program) == (TOKEN_PROGRAM, TOKEN_PROGRAM);
        // The clock, around the program's fifteen seconds.
        for seconds in [0u32, 1, 14, 15, 16, 3_600] {
            let mut later = fresh.clone();
            later.advance(seconds);
            let burnt = burnt_on(&name, &case, &later);
            if both_plain {
                assert_eq!(burnt.declared, 25_500, "{name}");
                plain = (plain.0.min(burnt.least), plain.1.max(burnt.most));
            }
            margins.note(&format!("{name}, {seconds} s on"), burnt);
        }
        // The observation account: never written, and at its last place.
        let mut unwritten = fresh.clone();
        write(&mut unwritten, &on_chain.observation_key, 8, &[0]);
        margins.note(
            &format!("{name}, an observation account never written"),
            burnt_on(&name, &case, &unwritten),
        );
        let mut last = fresh.clone();
        write(
            &mut last,
            &on_chain.observation_key,
            9,
            &99u16.to_le_bytes(),
        );
        margins.note(
            &format!("{name}, an observation account at its last place"),
            burnt_on(&name, &case, &last),
        );
        // Each of the bench's wallets, for itself and for another: the
        // burn moves by a few tens of units with the addresses, and by
        // no derivation.
        let pool = open(&fresh, &case);
        let Some((amount, pays)) =
            priced(&fresh, &*pool, &token_1).or(priced(&fresh, &*pool, &token_0))
        else {
            panic!("{name}: no swap has a price");
        };
        let input = if priced(&fresh, &*pool, &token_1).is_some() {
            token_1
        } else {
            token_0
        };
        let mut by_wallet = (u64::MAX, 0u64);
        for who in 0..WALLETS {
            for recipient in [wallet(who), wallet((who + 1) % WALLETS)] {
                let mut bench = fresh.as_wallet(who);
                let mut req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
                req.recipient = recipient;
                let ran = swap_alone(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{name}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{name}: wallet {who}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, pays))
                    .unwrap_or_else(|why| panic!("{name}: wallet {who}: {why}"));
                assert!(
                    u64::from(ran.leg.compute_units) >= ran.leg_units(),
                    "{name}"
                );
                by_wallet = (
                    by_wallet.0.min(ran.leg_units()),
                    by_wallet.1.max(ran.leg_units()),
                );
                by_wallets += 1;
            }
        }
        widest = widest.max(by_wallet.1 - by_wallet.0);
    }
    println!("two mints of the token program: {} to {}", plain.0, plain.1);
    // On the pools as recorded, at every clock and with either
    // observation account: how far under its number the swap furthest
    // under it burnt, and the nearest, in thousandths of the number.
    let as_recorded = (margins.furthest_under, margins.closest);

    // Mints under Token-2022 with more extensions than the recorded
    // ones, before the mint's own and after them; and a mint's transfer
    // fee written last, where it is looked up past every other.
    let mut written = 0;
    for name in [
        "raydium-cpmm-token-2022",
        "raydium-cpmm-token-2022-both",
        "raydium-cpmm-transfer-fee",
        "raydium-cpmm-transfer-fee-both",
        "raydium-cpmm-guarded-mint",
        "raydium-cpmm-guarded-thin",
    ] {
        let (case, fresh, token_0, token_1) = one(name);
        let on_chain = state(&fresh, &pool_of(&case));
        let as_recorded = declared(&fresh, &case);
        for (mint, token_program) in [
            (token_0, on_chain.token_0_program),
            (token_1, on_chain.token_1_program),
        ] {
            if token_program != TOKEN_2022_PROGRAM {
                continue;
            }
            let own = extensions_of(&fresh.account(&mint).unwrap().data);
            let more: Vec<(u16, Vec<u8>)> = quiet_extensions()
                .into_iter()
                .filter(|(kind, _)| own.iter().all(|(has, _)| has != kind))
                .collect();
            for count in [1usize, 4, more.len()] {
                for before in [true, false] {
                    let extensions: Vec<(u16, Vec<u8>)> = if before {
                        more[..count].iter().chain(&own).cloned().collect()
                    } else {
                        own.iter().chain(&more[..count]).cloned().collect()
                    };
                    let mut bench = fresh.clone();
                    write_extensions(&mut bench, &mint, &extensions);
                    let burnt = burnt_on(name, &case, &bench);
                    // Each extension more is declared, and what each that
                    // lets the mint's accounts take more lets a wallet's.
                    let for_accounts = more[..count]
                        .iter()
                        .filter(|(kind, _)| *kind == 4 || *kind == 16)
                        .count() as u32;
                    assert_eq!(
                        burnt.declared,
                        as_recorded + 270 * count as u32 + 125 * for_accounts,
                        "{name}: {count} more"
                    );
                    margins.note(&format!("{name}, {count} more extensions of {mint}"), burnt);
                    written += 1;
                }
            }
            // The transfer fee last.
            if let Some(at) = own.iter().position(|(kind, _)| *kind == 1) {
                let mut moved = own.clone();
                let fee = moved.remove(at);
                moved.push(fee);
                let mut bench = fresh.clone();
                write_extensions(&mut bench, &mint, &moved);
                let burnt = burnt_on(name, &case, &bench);
                assert_eq!(burnt.declared, as_recorded, "{name}");
                margins.note(&format!("{name}, the transfer fee of {mint} last"), burnt);
                written += 1;
            }
        }
    }
    println!(
        "{} swaps; a swap burnt at most {} thousandths under its leg's number, and the nearest \
         {}; {written} written mints",
        margins.swaps, margins.furthest_under, margins.closest
    );
    assert_eq!(
        (margins.swaps, by_wallets, widest, written, plain),
        (3142, 416, 62, 66, (24422, 25308)),
        "swaps, swaps wallet by wallet and the most the wallet moved a pool's burn, written \
         mints, the burn on two mints of the token program"
    );
    assert_eq!(
        (as_recorded, (margins.furthest_under, margins.closest)),
        ((112, 7), (161, 7)),
        "thousandths of its number the swap furthest under it burnt less, and the nearest: on \
         the pools as recorded, and with the written mints"
    );
}

/// The extensions a wallet can give its own token account of `mint`, a
/// mint under Token-2022, each as it is once switched on and off again: a
/// memo asked of every transfer in, and the guard against calls from
/// other programs, which any account can take; and where the mint allows
/// confidential transfers, the account's confidential state, with what it
/// owes in confidential fees where the mint keeps those too. Each at the
/// length of its type, written after the account's own.
fn a_wallets_own_extensions(bench: &Bench, mint: &Address) -> Vec<(u16, Vec<u8>)> {
    let of_the_mint = extensions_of(&bench.account(mint).unwrap().data);
    let mint_has = |kind: u16| of_the_mint.iter().any(|(has, _)| *has == kind);
    let mut own = vec![(8, vec![0]), (11, vec![0])];
    if mint_has(4) {
        // Approved, and taking credits of both kinds: a transfer in that
        // is not confidential is still taken.
        let mut confidential = vec![0; 295];
        confidential[0] = 1;
        confidential[261] = 1;
        confidential[262] = 1;
        own.push((5, confidential));
    }
    if mint_has(16) {
        own.push((17, vec![0; 64]));
    }
    own
}

/// Gives the trader's token account of each side under Token-2022 the
/// extensions a wallet can give it ([`a_wallets_own_extensions`]): how
/// many, on the two sides.
fn give_the_wallets_extensions(bench: &mut Bench, on_chain: &PoolState) -> usize {
    let mut given = 0;
    for (mint, token_program) in [
        (on_chain.token_0_mint, on_chain.token_0_program),
        (on_chain.token_1_mint, on_chain.token_1_program),
    ] {
        if token_program != TOKEN_2022_PROGRAM {
            continue;
        }
        let trader = bench.trader;
        let account = bench.fund(&trader, &mint, &token_program, 0).unwrap();
        let mut extensions = extensions_of(&bench.account(&account).unwrap().data);
        let more = a_wallets_own_extensions(bench, &mint);
        given += more.len();
        extensions.extend(more);
        write_extensions(bench, &account, &extensions);
    }
    given
}

/// What a wallet can hold of `mint`, at most: what the mint has issued
/// less what the pool's vault holds of it; of SOL, five hundred million
/// SOL, under what there is.
fn the_most_a_wallet_holds(bench: &Bench, mint: &Address, vault: &Address, native: bool) -> u64 {
    if native {
        return 500_000_000_000_000_000;
    }
    let supply = u64::from_le_bytes(
        bench.account(mint).unwrap().data[36..44]
            .try_into()
            .unwrap(),
    );
    let vault = bench.account(vault).unwrap().data;
    let held = u64::from_le_bytes(
        vault[AT_ACCOUNT_AMOUNT..AT_ACCOUNT_AMOUNT + 8]
            .try_into()
            .unwrap(),
    );
    supply.saturating_sub(held)
}

/// **A leg declares what its swap burns at the largest amounts a wallet
/// can hold, and where the wallet's own token accounts carry what any
/// wallet can give them.** On every recorded pool, each way and in each
/// mode, for two of the bench's wallets: inputs of a million, of a
/// trillion and of a quintillion atoms, of half and of all a wallet can
/// hold of the input; and outputs of the same sizes under the reserve, of
/// half of it, of all but a hundredth and all but a ten-thousandth, that
/// cost no more than a wallet can hold. Each with the trader's token
/// accounts as the token programs make them, again with those under
/// Token-2022 carrying the extensions a wallet can give them, switched
/// off, and again with both at the costliest state their owner can leave
/// them in with the token program's own instructions, the account the
/// swap takes from with the memo first and the other with the guard
/// first, each with room for every extension, its owner its delegate,
/// for exactly what the swap takes from the first, and its owner its
/// close authority ([`Bench::leave_own`]).
/// Each swap is held to its quote and to its leg's number.
#[test]
fn a_leg_declares_what_its_swap_burns_at_the_largest_amounts_and_on_a_wallets_own_extensions() {
    let mut margins = Margins::default();
    let (mut sizes, mut extended, mut by_extension) = (0u32, 0u32, 0u64);
    // The least a leg declared over its burn with the accounts at their
    // costliest, and the most they cost a swap.
    let (mut costliest_closest, mut costliest_most) = (u64::MAX, 0u64);
    for (name, case, fresh, token_0, token_1) in pools() {
        let on_chain = state(&fresh, &pool_of(&case));
        let reserves = typed(&fresh, &case)
            .tracked_reserves(&fresh.chain())
            .unwrap();
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let mut burnt = Burnt {
            least: u64::MAX,
            most: 0,
            swaps: 0,
            declared: declared(&fresh, &case),
        };
        for (input, reserve_out, vault_in) in [
            (token_0, reserves.token_1, on_chain.token_0_vault),
            (token_1, reserves.token_0, on_chain.token_1_vault),
        ] {
            let native = pair.side(&input).unwrap().native;
            let most = the_most_a_wallet_holds(&fresh, &input, &vault_in, native);
            let magnitudes = [1_000_000u64, 1_000_000_000_000, 1_000_000_000_000_000_000];
            let ins = magnitudes
                .into_iter()
                .filter(|amount| *amount <= most)
                .chain([most / 2, most]);
            let outs = magnitudes
                .into_iter()
                .filter(|amount| *amount < reserve_out)
                .chain([
                    reserve_out / 2,
                    reserve_out - reserve_out / 100,
                    reserve_out - reserve_out / 10_000,
                ]);
            let asked: Vec<(Mode, u64)> = ins
                .map(|amount| (Mode::ExactIn, amount))
                .chain(outs.map(|amount| (Mode::ExactOut, amount)))
                .collect();
            for who in [0, 7] {
                let plain = fresh.as_wallet(who);
                let mut own = plain.clone();
                let given = give_the_wallets_extensions(&mut own, &on_chain);
                // The account the swap pays into at its costliest; the one
                // it takes from, below, by what each swap takes.
                let mut costliest = plain.clone();
                let trader = costliest.trader;
                let mut taken_from = None;
                for (mint, program) in [
                    (on_chain.token_0_mint, on_chain.token_0_program),
                    (on_chain.token_1_mint, on_chain.token_1_program),
                ] {
                    let account = costliest.fund(&trader, &mint, &program, 0).unwrap();
                    if mint == input {
                        taken_from = Some(account);
                    } else {
                        costliest
                            .leave_own(&account, 11, Some(u64::MAX), true, true)
                            .unwrap();
                    }
                }
                let taken_from = taken_from.unwrap();
                for (mode, amount) in &asked {
                    let (mode, amount) = (*mode, *amount);
                    let Ok(quoted) = quote(&plain, &*pool, &input, amount, mode, Walk::WIDEST)
                    else {
                        continue;
                    };
                    if mode == Mode::ExactOut && quoted.amount > most {
                        continue;
                    }
                    let what = format!("{name}: wallet {who}, {amount} of {input}, {mode:?}");
                    let mut ran = Vec::new();
                    for (bench, own) in [(&plain, false), (&own, true)] {
                        if own && given == 0 {
                            continue;
                        }
                        let what = format!("{what}, its own extensions {own}");
                        let mut bench = bench.clone();
                        let done =
                            held_on(&what, &case, &mut bench, &*pool, &input, amount, mode, true);
                        assert!(done.within_the_limit, "{what}: alone, and past its limit");
                        assert_eq!(done.declared, burnt.declared, "{what}");
                        burnt.least = burnt.least.min(done.units);
                        burnt.most = burnt.most.max(done.units);
                        burnt.swaps += 1;
                        extended += u32::from(own);
                        ran.push(done.units);
                    }
                    if let [plain, own] = ran[..] {
                        // What the wallet's extensions cost, each on
                        // average, given together.
                        by_extension = by_extension.max(own.saturating_sub(plain) / given as u64);
                    }
                    // The account the swap takes from, its owner its
                    // delegate for exactly what the swap takes: the last
                    // transfer clears it.
                    let what = format!("{what}, at their costliest");
                    let taken = match mode {
                        Mode::ExactIn => amount,
                        Mode::ExactOut => quoted.amount,
                    };
                    let mut left = costliest.clone();
                    left.leave_own(&taken_from, 8, Some(taken), true, true)
                        .unwrap();
                    let done = held_on(&what, &case, &mut left, &*pool, &input, amount, mode, true);
                    assert!(done.within_the_limit, "{what}: alone, and past its limit");
                    let over = u64::from(done.declared)
                        .checked_sub(done.units)
                        .unwrap_or_else(|| panic!("{what}: burnt {} past", done.units));
                    costliest_closest = costliest_closest.min(over);
                    costliest_most = costliest_most.max(done.units.saturating_sub(ran[0]));
                    sizes += 1;
                }
            }
        }
        println!(
            "{name}: burnt {} to {} of {} declared, {} swaps",
            burnt.least, burnt.most, burnt.declared, burnt.swaps
        );
        margins.note(&name, burnt);
    }
    println!(
        "{sizes} sizes, {extended} swaps with the wallet's own extensions, which cost at most \
         {by_extension} each on average, given together; a swap burnt at most {} thousandths \
         under its leg's number, and the nearest {}",
        margins.furthest_under, margins.closest
    );
    assert_eq!(
        (sizes, margins.swaps, extended, by_extension),
        (484, 642, 158, 124),
        "amounts asked, swaps, swaps with the wallet's own extensions, and the most the wallet's \
         extensions cost each on average, given together"
    );
    assert_eq!(
        (margins.furthest_under, margins.closest),
        (104, 6),
        "thousandths of its number the swap furthest under it burnt less, and the nearest"
    );
    println!(
        "with the accounts at their costliest: {costliest_closest} under at the closest, \
         {costliest_most} more at the most"
    );
    // The accounts at their costliest cost a swap more than the 250
    // units a side under Token-2022 counts for them, 637 at the most on
    // a pool of two such mints, and the leg's other parts cover it.
    assert_eq!(
        (costliest_closest, costliest_most),
        (107, 637),
        "with the accounts at their costliest: the least a leg declared over its burn, and the \
         most the accounts cost a swap"
    );
}
