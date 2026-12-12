//! **The Raydium V4 module against the Raydium AMM v4 program.**
//!
//! Every recorded pool (deep and thin, with SOL as its coin and as its pc,
//! one that owes fees out of its vaults, one that waits for its first
//! trade, one that is not open yet, one of a single atom a side, one whose
//! coin vault is near the most a balance can be) is opened by the module
//! from the bench's accounts. The module quotes, builds, and the program
//! runs what it built with a slippage of zero: a quote one atom above what
//! the program pays reverts, one atom below fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    creations, holds, is_an_error_of, is_the_venues, names, one_atom_short, quote, recorded,
    request, swap, swap_alone, trades_by_its_bytes, unaccounted, with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::TOKEN_PROGRAM;
use dad_tx::budget::{compute_limit, Creation, LegUnits};
use dad_venue::{check, Address, Candidate, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_raydium_v4::accounts::AmmInfo;
use dad_venue_raydium_v4::trade::{self, Amounts};
use dad_venue_raydium_v4::{program, V4Pool, MODULE};

const CASES: &str = "raydium-v4-";

/// The program's own error for a swap past its limit, by its number and
/// the words its log gives it: an output under its minimum, or an input
/// over its maximum (`ExceededSlippage`, "Exceeded desired slippage
/// limit").
const EXCEEDED_SLIPPAGE: u32 = 30;

/// The program's own errors, by their numbers and the words its log gives
/// them: a token account that does not match the pool ("User token input
/// does not match AMM"), and a pool of one mint ("Not allowed due to same
/// mint").
const INVALID_USER_TOKEN: u32 = 42;
/// A pool whose status, or the time it opens at, lets it no swap
/// ("Invalid status").
const INVALID_STATUS: u32 = 22;
/// A pool that owes more out of a vault than the vault holds ("Checked
/// subtraction overflow").
const OWES_PAST_ITS_VAULT: u32 = 32;
/// A side with nothing left to swap into ("Insufficient funds").
const NO_FUNDS: u32 = 40;
/// And a swap that would pay nothing ("Invalid input").
const PAYS_NOTHING: u32 = 29;
/// The token program's own error for a frozen account ("Account is
/// frozen").
const FROZEN_ACCOUNT: u32 = 17;
const ONE_MINT: u32 = 59;

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 6] = [
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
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

fn state(bench: &Bench, key: &Address) -> AmmInfo {
    AmmInfo::decode(&bench.account(key).unwrap().data).unwrap()
}

/// The balance of a token account of the bench.
fn balance(bench: &Bench, key: &Address) -> u64 {
    dad_token::account::balance(&bench.chain(), key).unwrap()
}

/// Writes `bytes` into an account of the bench at `at`.
fn write(bench: &mut Bench, key: &Address, at: usize, bytes: &[u8]) {
    let mut account = bench.account(key).unwrap();
    account.data[at..at + bytes.len()].copy_from_slice(bytes);
    bench.svm.set_account(*key, account).unwrap();
}

/// **What the program says it priced a swap on**, read from the line it
/// logs: the pool's two reserves before the swap, and what the swap paid
/// or took.
fn logged(logs: &[String]) -> (u64, u64, u64) {
    let mut lines = logs
        .iter()
        .filter_map(|line| line.strip_prefix("Program log: ray_log: "))
        .filter_map(dad_conformance::rpc::unbase64);
    let data = lines.next().expect("no line of a swap in the logs");
    assert!(lines.next().is_none(), "two swaps in one transaction");
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    // The kind of line, two amounts, the direction, the trader's balance,
    // the two reserves, and what the swap paid or took.
    assert!(matches!(data[0], 3 | 4), "{data:?}");
    assert_eq!(data.len(), 57);
    (word(33), word(41), word(49))
}

/// Sets the bench's clock to `unix_timestamp`.
fn set_time(bench: &mut Bench, unix_timestamp: i64) {
    let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
    clock.unix_timestamp = unix_timestamp;
    bench.svm.set_sysvar(&clock);
}

/// What a swap did, held to its quote and to what every swap is held to.
struct Done {
    received: u64,
    paid: u64,
    units: u64,
    /// The fee the quote stated.
    fee: u64,
    /// Whether what the program paid leaves that fee and no other.
    fee_to_the_atom: bool,
}

/// **A swap at zero slippage, held to the module's quote**: with the
/// input pinned the destination receives the quote to the atom and the
/// source loses the amount; with the output pinned the destination
/// receives the amount and the source loses the quote. The limit the leg
/// wrote is the request's, the reserves the program says it priced on are
/// the module's, the fee the quote states is the one the program's own
/// numbers leave, and everything a swap is held to holds.
fn held(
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

/// [`held`] on `pool`, a pool the caller opened; `alone` sends the leg
/// with nothing beside it, where the wallet's token accounts are there
/// already.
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
    let what = format!("{name}: {amount} of {input}, {mode:?}");
    let quoted = quote(bench, pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    assert_eq!(quoted.fee_mint, *input, "{what}");
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let req = request(bench, pool, input, amount_in, amount_out, mode);
    one_atom_short(bench, pool, &req, EXCEEDED_SLIPPAGE)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let tracked = V4Pool::at(key, &bench.chain())
        .unwrap()
        .tracked_reserves(&bench.chain())
        .unwrap();
    let sent = if alone {
        swap_alone(bench, pool, &req)
    } else {
        swap(bench, pool, &req)
    };
    let ran = sent
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let received = ran.outcome.token_delta(&ran.leg.destination);
    let paid = -ran.outcome.token_delta(&ran.leg.source);
    assert_eq!(
        (paid, received),
        (i128::from(amount_in), i128::from(amount_out)),
        "{what}: paid and received"
    );
    // What the leg declares is what its swap burnt and a fifth more, or
    // more: the swap's own number, with no room in it for what a caller
    // puts beside the swap.
    let units = ran.leg_units();
    assert!(
        u64::from(ran.leg.compute_units) * 5 >= units * 6,
        "{what}: burnt {units} of the {} declared",
        ran.leg.compute_units
    );
    assert_eq!(
        ran.leg.amount_in_at.is_some(),
        mode == Mode::ExactIn,
        "{what}"
    );
    // The reserves the program priced on, as it logs them: the module's.
    let (coin, pc, moved) = logged(&ran.outcome.logs);
    assert_eq!((coin, pc), (tracked.coin, tracked.pc), "{what}: reserves");
    assert_eq!(
        moved,
        match mode {
            Mode::ExactIn => amount_out,
            Mode::ExactOut => amount_in,
        },
        "{what}: what the program says it paid or took"
    );
    // The fee, from the program's two reserves and what it paid. With the
    // input pinned, every input net of its fee that the curve pays this
    // output for leaves a fee: the quote's is one of them, and where one
    // atom of input moves the output it is the only one. With the output
    // pinned, the fee is what the swap took past the least the curve asks
    // for the output.
    let (reserve_in, reserve_out) = if *input == pair.base.mint {
        (u128::from(coin), u128::from(pc))
    } else {
        (u128::from(pc), u128::from(coin))
    };
    let out = u128::from(amount_out);
    let least = (reserve_in * out).div_ceil(reserve_out - out);
    let fee_to_the_atom = match mode {
        Mode::ExactIn => {
            // The largest net that still pays `out` and not an atom more.
            let most = ((out + 1) * reserve_in - 1) / (reserve_out - out - 1);
            let net = u128::from(amount_in - quoted.fee_amount);
            assert!(least <= net && net <= most, "{what}: the fee");
            least == most
        }
        Mode::ExactOut => {
            assert_eq!(
                u128::from(quoted.fee_amount),
                u128::from(amount_in) - least,
                "{what}: the fee"
            );
            true
        }
    };
    Done {
        received: received as u64,
        paid: paid as u64,
        units,
        fee: quoted.fee_amount,
        fee_to_the_atom,
    }
}

/// **A swap the module refuses is one the program refuses**: the same
/// swap, built for one atom out, is sent all the same. `None` where the
/// module builds no leg for it either.
fn refused_by_both(case: &Case, fresh: &Bench, input: &Address, amount: u64) -> Option<String> {
    let pool = open(fresh, case);
    let mut bench = fresh.clone();
    let req = request(&bench, &*pool, input, amount, 1, Mode::ExactIn);
    let sent = swap(&mut bench, &*pool, &req).ok()?;
    let why = sent
        .outcome
        .err()
        .unwrap_or_else(|| panic!("{input} {amount}: the module refuses and the program ran"));
    assert!(
        is_an_error_of(&why, &program::PROGRAM),
        "{input} {amount}: not the program's own refusal: {why}"
    );
    Some(why)
}

/// The first amount of the ladder the pool prices for `input`, and what it
/// pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER.into_iter().find_map(|amount| {
        quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (amount, quoted.amount))
    })
}

/// **The program refuses the swap of a pool as it trades, sent to the pool
/// as `written`**: the leg is built on `fresh`, where the module builds
/// one, and run on `written`, where the module has no quote for it. The
/// refusal is `by`'s.
fn refused_as_written(
    what: &str,
    case: &Case,
    fresh: &Bench,
    written: &Bench,
    input: &Address,
    amount: u64,
    by: By,
) -> String {
    let pool = open(fresh, case);
    let side = pool.pair().side(input).unwrap();
    let req = request(fresh, &*pool, input, amount, 1, Mode::ExactIn);
    let leg = pool
        .leg(&req, &fresh.chain(), &fresh.clock())
        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
    let mut bench = written.clone();
    let trader = bench.trader;
    bench
        .fund(&trader, input, &side.token_program, amount)
        .unwrap();
    let why = bench
        .run(&leg)
        .err()
        .unwrap_or_else(|| panic!("{what}: the program ran it"));
    by.holds(what, &why);
    why
}

/// **Who refuses a swap, and how**: an error of a program's own, by its
/// number (the venue's, or the token program it calls), or the venue's program
/// stopped by a panic, which the runtime reports as a program that failed
/// to complete: what the program does on a status it does not have, on a
/// fee of more than the whole swap or over nothing, and on an output of
/// all a reserve holds or more.
#[derive(Debug, Clone, Copy)]
enum By {
    Code(Address, u32),
    Panic,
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
        };
        assert!(held, "{what}: refused, and not as {self:?}: {why}");
    }
}

/// The pool that is not open at the slot it was recorded at, and the one
/// with a vault its mint's issuer froze.
const NOT_OPEN: &str = "raydium-v4-not-open";
const FROZEN: &str = "raydium-v4-frozen-vault";

/// The cases whose pool trades at the slot it was recorded at.
fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(name, _, _)| name != NOT_OPEN && name != FROZEN)
        .collect()
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets and in each mode, was recorded or was asked for at
/// the slot and found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named, mut no_leg) = (0, 0, 0);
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
                    match pool.leg(&req, &bench.chain(), &bench.clock()) {
                        Ok(leg) => {
                            let keys = names(&leg);
                            named += keys.len();
                            assert_eq!(
                                unaccounted(&case, &bench, keys),
                                [],
                                "{what}: wallet {who}, {mode:?}: named"
                            );
                        }
                        // The pool that is not open yet has no leg to
                        // name anything.
                        Err(_) => {
                            assert_eq!(name, NOT_OPEN);
                            no_leg += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        (read, named, no_leg),
        (36, 3_840, 32),
        "accounts read, accounts named, requests with no leg"
    );
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool that trades; and where the module has no
/// number, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut fees) = (0, 0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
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
                        fees += u32::from(done.fee_to_the_atom);
                        println!(
                            "{name}: {amount} of {input}: {} out, burnt {}",
                            done.received, done.units
                        );
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let why = refused_by_both(&case, &fresh, &input, amount)
                            .unwrap_or_else(|| panic!("{name}: {amount} of {input}: no leg"));
                        println!("{name}: {amount} of {input}: refused by both ({why})");
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
        // What the descriptor says of the venue holds on a swap of each
        // side that the pool prices.
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, quoted)) = priced(&fresh, &*pool, &input) else {
                assert_eq!(name, "raydium-v4-one-atom");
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
        }
    }
    println!("a swap burnt {least} to {most} compute units");
    assert_eq!(
        (ran_all, refused, fees),
        (68, 16, 33),
        "swaps to the atom, refused by both, swaps whose fee is the only one"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, each way, from an atom to a seventh of the reserve; and all the
/// pool holds of a token, or more, has no price and is refused.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut no_price, mut refused) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let key = pool.key();
        let pair = pool.pair();
        let reserves = V4Pool::at(key, &fresh.chain())
            .unwrap()
            .tracked_reserves(&fresh.chain())
            .unwrap();
        for (input, reserve) in [
            (pair.quote.mint, reserves.coin),
            (pair.base.mint, reserves.pc),
        ] {
            for want in [1, reserve / 1_000_000, reserve / 1_000, reserve / 7] {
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
                    Err(Refusal::NoDepth) => no_price += 1,
                    Err(other) => panic!("{name}: {want} out for {input}: {other}"),
                }
            }
            // All of the reserve, and an atom more: no price, and the
            // program does not pay it.
            for want in [reserve, reserve + 1] {
                assert_eq!(
                    quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST),
                    Err(Refusal::NoDepth),
                    "{name}: {want}"
                );
                let mut bench = fresh.clone();
                let req = request(&bench, &*pool, &input, u64::MAX / 4, want, Mode::ExactOut);
                let sent = swap(&mut bench, &*pool, &req).unwrap();
                let why = sent
                    .outcome
                    .err()
                    .unwrap_or_else(|| panic!("{name}: the program paid {want}"));
                By::Panic.holds(&format!("{name}: {want} out"), &why);
                refused += 1;
            }
        }
    }
    assert_eq!(
        (ran_all, no_price, refused),
        (48, 2, 28),
        "pinned swaps, with no price, refused by both"
    );
}

/// **A leg for another wallet pays that wallet**, each way: the program
/// pays into the token account its instruction names, whoever owns it.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_all = 0;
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
    assert_eq!(paid_all, 12, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's, and the two of them are the
/// only signers. A swap creates nothing and extends nothing: the leg
/// declares no rent, and the trader, who signs and is named read-only,
/// has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, _)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let mut bench = fresh.clone();
            bench.payer = dad_conformance::bench::wallet(3);
            let trader = bench.trader;
            let lamports = bench.account(&trader).unwrap().lamports;
            held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
            assert_eq!(
                bench.account(&trader).unwrap().lamports,
                lamports,
                "{name}: the trader's lamports"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 12, "swaps another wallet paid for");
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
        (22, 6),
        "legs run with another input, without a price"
    );
}

/// **A pool prices on its vaults less the fees it owes out of them.** The
/// recorded pool owes fees in both tokens: the reserves the module tells
/// are the vaults' balances less those, they are the two numbers the
/// program logs for every swap, and a price on the balances themselves is
/// another number. Then the fees owed are written: at half of each vault
/// the swaps still pay the quote to the atom; at all of a vault there is
/// no depth, and at an atom more the state does not read; the program
/// refuses both.
#[test]
fn a_pool_prices_on_its_vaults_less_the_fees_it_owes() {
    let name = "raydium-v4-fees-owed";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    assert!(on_chain.need_take_pnl_coin > 0 && on_chain.need_take_pnl_pc > 0);
    let typed = V4Pool::at(key, &fresh.chain()).unwrap();
    let reserves = typed.tracked_reserves(&fresh.chain()).unwrap();
    assert_eq!(
        (reserves.coin_vault, reserves.pc_vault),
        (
            balance(&fresh, &on_chain.coin_vault),
            balance(&fresh, &on_chain.pc_vault)
        )
    );
    assert_eq!(
        (reserves.coin, reserves.pc),
        (
            reserves.coin_vault - on_chain.need_take_pnl_coin,
            reserves.pc_vault - on_chain.need_take_pnl_pc
        )
    );
    let (coin, pc) = (on_chain.coin_mint, on_chain.pc_mint);
    // Each way and in each mode, held to the reserves the program logs.
    let mut ran_all = 0;
    let mut others = 0;
    for amount in LADDER {
        for (input, vault_in, vault_out) in [
            (pc, reserves.pc_vault, reserves.coin_vault),
            (coin, reserves.coin_vault, reserves.pc_vault),
        ] {
            let pool = open(&fresh, &case);
            let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            let mut bench = fresh.clone();
            held(name, &case, &mut bench, &input, amount, Mode::ExactIn);
            ran_all += 1;
            // The same swap priced on what the vaults hold.
            let on_vaults =
                dad_venue_raydium_v4::price::exact_in(amount, vault_in, vault_out, typed.fee())
                    .unwrap();
            others += u32::from(on_vaults.amount != quoted.amount);
        }
    }
    assert_eq!(
        (ran_all, others),
        (11, 9),
        "swaps, and the ones a price on the vaults gets wrong"
    );

    // Half of each vault owed.
    let mut half = fresh.clone();
    write(
        &mut half,
        &key,
        192,
        &(reserves.coin_vault / 2).to_le_bytes(),
    );
    write(&mut half, &key, 200, &(reserves.pc_vault / 2).to_le_bytes());
    for (input, amount) in [(pc, 1_000_000_000u64), (coin, 500_000_000_000)] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let mut bench = half.clone();
            let amount = match mode {
                Mode::ExactIn => amount,
                Mode::ExactOut => {
                    quote(
                        &half,
                        &*open(&half, &case),
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    )
                    .unwrap()
                    .amount
                }
            };
            held(name, &case, &mut bench, &input, amount, mode);
        }
    }
    // All of a vault owed: nothing to price on. An atom more: the account
    // owes what its vault does not hold.
    let mut refused = 0;
    for (at, vault) in [(192, reserves.coin_vault), (200, reserves.pc_vault)] {
        for (owed, answer) in [
            (vault, Refusal::NoDepth),
            (
                vault + 1,
                Refusal::Degenerate("a vault holds less than the fees the pool owes"),
            ),
            (
                u64::MAX,
                Refusal::Degenerate("a vault holds less than the fees the pool owes"),
            ),
        ] {
            let mut written = fresh.clone();
            write(&mut written, &key, at, &owed.to_le_bytes());
            let pool = open(&written, &case);
            for input in [pc, coin] {
                for (mode, amount) in [(Mode::ExactIn, 1_000_000_000), (Mode::ExactOut, 1_000)] {
                    assert_eq!(
                        quote(&written, &*pool, &input, amount, mode, Walk::WIDEST),
                        Err(answer.clone()),
                        "{owed} owed at {at}: {input}, {mode:?}"
                    );
                }
                let what = format!("{name}: {owed} owed at {at}: {input}");
                let why = refused_as_written(
                    &what,
                    &case,
                    &fresh,
                    &written,
                    &input,
                    1_000_000_000,
                    // All of a vault owed leaves nothing on that side: the
                    // program refuses a swap into it as having no funds,
                    // and one out of it as paying under its minimum. More
                    // than all, and its subtraction stops.
                    match (owed == vault, (at == 192) == (input == coin)) {
                        (true, true) => By::Code(program::PROGRAM, NO_FUNDS),
                        (true, false) => By::Code(program::PROGRAM, EXCEEDED_SLIPPAGE),
                        (false, _) => By::Code(program::PROGRAM, OWES_PAST_ITS_VAULT),
                    },
                );
                println!("{what}: refused by both ({why})");
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 12);
}

/// **The fee is the pool's own fraction of the input**, rounded up. The
/// fraction is written on a recorded pool: at none, at the same fee over
/// another denominator, at three sevenths and at all but a ten-thousandth
/// the swaps pay the quote to the atom, each way and in each mode. A fee
/// of the whole swap or more, or over nothing, has no quote, and the
/// program refuses the swap.
#[test]
fn the_fee_is_the_pools_own_fraction_of_the_input() {
    let name = "raydium-v4-sol-usdc";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    assert_eq!(
        (on_chain.swap_fee_numerator, on_chain.swap_fee_denominator),
        (25, 10_000)
    );
    let (coin, pc) = (on_chain.coin_mint, on_chain.pc_mint);
    let with_fee = |numerator: u64, denominator: u64| {
        let mut bench = fresh.clone();
        write(&mut bench, &key, 176, &numerator.to_le_bytes());
        write(&mut bench, &key, 184, &denominator.to_le_bytes());
        bench
    };
    let mut ran_all = 0;
    for (numerator, denominator, bps) in [
        (0u64, 10_000u64, 0u64),
        (25, 10_000, 25),
        (1, 400, 25),
        (25, 100_000, 3),
        (3, 7, 4_286),
        (9_999, 10_000, 9_999),
    ] {
        let written = with_fee(numerator, denominator);
        let typed = V4Pool::at(key, &written.chain()).unwrap();
        for input in [pc, coin] {
            assert_eq!(
                typed.fee_bps(&input, &written.clock()),
                Ok(Some(bps)),
                "{numerator}/{denominator}"
            );
            for (mode, amount) in [
                (Mode::ExactIn, 1_000_000_007u64),
                (Mode::ExactIn, 123_456_789),
                (Mode::ExactOut, 1_000_003),
            ] {
                let mut bench = written.clone();
                let what = format!("{name}, fee {numerator}/{denominator}");
                held(&what, &case, &mut bench, &input, amount, mode);
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 36, "swaps at a written fee");
    // The fee at the pool's own rate, in the quote: a quarter of a
    // hundredth of the input, rounded up.
    let quoted = quote(
        &fresh,
        &*open(&fresh, &case),
        &pc,
        1_000_000_007,
        Mode::ExactIn,
        Walk::WIDEST,
    )
    .unwrap();
    assert_eq!((quoted.fee_amount, quoted.fee_mint), (2_500_001, pc));

    let mut refused = 0;
    let whole = Refusal::Degenerate("the pool's swap fee is the whole swap or more");
    for (numerator, denominator) in [(10_000u64, 10_000u64), (20_000, 10_000), (1, 0), (0, 0)] {
        let written = with_fee(numerator, denominator);
        let pool = open(&written, &case);
        let typed = V4Pool::at(key, &written.chain()).unwrap();
        // A fee of the whole swap leaves nothing to pay, which the program
        // refuses as under the minimum; more than all, or over nothing, and
        // its arithmetic panics.
        let by = if numerator == denominator && denominator > 0 {
            By::Code(program::PROGRAM, EXCEEDED_SLIPPAGE)
        } else {
            By::Panic
        };
        for input in [pc, coin] {
            assert_eq!(typed.fee_bps(&input, &written.clock()), Err(whole.clone()));
            for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                assert_eq!(
                    quote(&written, &*pool, &input, amount, mode, Walk::WIDEST),
                    Err(whole.clone()),
                    "{numerator}/{denominator}: {input}, {mode:?}"
                );
            }
            let what = format!("{name}, fee {numerator}/{denominator}: {input}");
            let why = refused_as_written(&what, &case, &fresh, &written, &input, 1_000_000, by);
            println!("{what}: refused by both ({why})");
            refused += 1;
        }
    }
    assert_eq!(refused, 8);
}

/// **A pool swaps by its status.** The status is written on a recorded
/// pool. The two that swap do: the swaps pay the quote, and the status is
/// left as it was. The four that do not, an account never made a pool and
/// a status the program does not have: no quote, no leg, and the program
/// refuses the swap built while the pool traded.
///
/// A pool that waits for its first trade swaps from the second it opens
/// at, and its first swap makes it a pool that swaps: on two recorded
/// pools that have waited since they were made, and with the time written.
#[test]
fn a_pool_swaps_by_its_status() {
    let name = "raydium-v4-sol-usdc";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    let (coin, pc) = (on_chain.coin_mint, on_chain.pc_mint);
    let with_status = |status: u64| {
        let mut bench = fresh.clone();
        write(&mut bench, &key, 0, &status.to_le_bytes());
        bench
    };
    let (mut ran_all, mut refused) = (0, 0);
    for status in [1u64, 6] {
        let written = with_status(status);
        let pool = open(&written, &case);
        trades_by_its_bytes(&MODULE, &written, &*pool, true, &format!("status {status}"))
            .unwrap_or_else(|why| panic!("{why}"));
        for input in [pc, coin] {
            let mut bench = written.clone();
            held(name, &case, &mut bench, &input, 1_000_000, Mode::ExactIn);
            assert_eq!(state(&bench, &key).status, status);
            ran_all += 1;
        }
    }
    for status in [0u64, 2, 3, 4, 5, 8, 255] {
        let written = with_status(status);
        let opened = MODULE.open(&Candidate::account(key), &written.chain());
        match status {
            0 => assert_eq!(
                opened.err(),
                Some(Refusal::Degenerate("the account was never made a pool"))
            ),
            8 | 255 => assert_eq!(
                opened.err(),
                Some(Refusal::Unsupported(
                    "a status of the pool this module does not know"
                ))
            ),
            _ => {
                let pool = opened.unwrap();
                // Its bytes stop it: a caller learns so from the account.
                trades_by_its_bytes(
                    &MODULE,
                    &written,
                    &*pool,
                    false,
                    &format!("status {status}"),
                )
                .unwrap_or_else(|why| panic!("{why}"));
                let typed = V4Pool::at(key, &written.chain()).unwrap();
                for input in [pc, coin] {
                    // No swap, and no fee.
                    assert_eq!(
                        typed.fee_bps(&input, &written.clock()),
                        Err(Refusal::Inactive("the pool's status does not swap")),
                        "status {status}"
                    );
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        assert_eq!(
                            quote(&written, &*pool, &input, 1_000_000, mode, Walk::WIDEST),
                            Err(Refusal::Inactive("the pool's status does not swap")),
                            "status {status}"
                        );
                    }
                    let req = request(&written, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
                    assert!(pool.leg(&req, &written.chain(), &written.clock()).is_err());
                }
            }
        }
        // A status the program does not have stops it with a panic.
        let by = match status {
            8 | 255 => By::Panic,
            _ => By::Code(program::PROGRAM, INVALID_STATUS),
        };
        for input in [pc, coin] {
            let what = format!("{name}, status {status}: {input}");
            let why = refused_as_written(&what, &case, &fresh, &written, &input, 1_000_000, by);
            println!("{what}: refused by both ({why})");
            refused += 1;
        }
    }

    // Waiting for its first trade, with the time it opens at written
    // around the clock.
    let now = fresh.clock().unix_timestamp;
    let waiting = |opens: i64| {
        let mut bench = with_status(7);
        write(&mut bench, &key, 224, &(opens as u64).to_le_bytes());
        bench
    };
    for opens in [now, now - 1, 0] {
        for input in [pc, coin] {
            let mut bench = waiting(opens);
            held(name, &case, &mut bench, &input, 1_000_000, Mode::ExactIn);
            assert_eq!(state(&bench, &key).status, 6, "opens at {opens}");
            ran_all += 1;
        }
    }
    let ahead = waiting(now + 1);
    let pool = open(&ahead, &case);
    // Refused for the clock, not for its bytes: by its bytes it trades.
    trades_by_its_bytes(&MODULE, &ahead, &*pool, true, "opening a second on")
        .unwrap_or_else(|why| panic!("{why}"));
    for input in [pc, coin] {
        assert_eq!(
            V4Pool::at(key, &ahead.chain())
                .unwrap()
                .fee_bps(&input, &ahead.clock()),
            Err(Refusal::Inactive("the pool is not open yet"))
        );
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                quote(&ahead, &*pool, &input, 1_000_000, mode, Walk::WIDEST),
                Err(Refusal::Inactive("the pool is not open yet"))
            );
        }
        let what = format!("{name}, opening a second on: {input}");
        let why = refused_as_written(
            &what,
            &case,
            &fresh,
            &ahead,
            &input,
            1_000_000,
            By::Code(program::PROGRAM, INVALID_STATUS),
        );
        println!("{what}: refused by both ({why})");
        refused += 1;
        // A second later it trades.
        let mut bench = ahead.clone();
        set_time(&mut bench, now + 1);
        held(name, &case, &mut bench, &input, 1_000_000, Mode::ExactIn);
        ran_all += 1;
    }

    // The two recorded pools nobody has traded on since they opened.
    for name in ["raydium-v4-waiting", "raydium-v4-huge-coin"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        assert_eq!(on_chain.status, 7, "{name}");
        assert!((on_chain.pool_open_time as i64) < fresh.clock().unix_timestamp);
        for input in [on_chain.pc_mint, on_chain.coin_mint] {
            let pool = open(&fresh, &case);
            let (amount, _) = priced(&fresh, &*pool, &input).unwrap();
            let mut bench = fresh.clone();
            held(name, &case, &mut bench, &input, amount, Mode::ExactIn);
            assert_eq!(state(&bench, &key).status, 6, "{name}");
            ran_all += 1;
        }
    }
    assert_eq!((ran_all, refused), (16, 16), "swaps, and refused by both");
}

/// **A pool that is not open yet has no quote and no leg, and the program
/// refuses its swap.** The recorded pool opens a year after its slot. The
/// swap is the module's own instruction, built by hand, since the module
/// builds no leg. With the clock set at the second the pool opens it
/// trades, to the atom; a second before, it does not. The time a pool
/// opens at is an unsigned number: one written past the largest second a
/// clock can tell is never reached, and is not a time before 1970.
#[test]
fn a_pool_that_is_not_open_yet_is_refused_by_both() {
    let (_, case, fresh) = recorded(NOT_OPEN).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    let opens = on_chain.pool_open_time as i64;
    assert_eq!(on_chain.status, 7);
    assert!(opens > fresh.clock().unix_timestamp + 300 * 86_400);
    let pool = open(&fresh, &case);
    let pair = pool.pair();
    let mut refused = 0;
    let now = fresh.clock().unix_timestamp;
    for (at, written) in [
        (now, None),
        (opens - 1, None),
        (now, Some(1u64 << 63)),
        (now, Some(u64::MAX)),
    ] {
        let mut early = fresh.clone();
        set_time(&mut early, at);
        if let Some(opens_at) = written {
            write(&mut early, &key, 224, &opens_at.to_le_bytes());
        }
        let pool = open(&early, &case);
        for input in [pair.quote.mint, pair.base.mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    quote(&early, &*pool, &input, 1_000, mode, Walk::WIDEST),
                    Err(Refusal::Inactive("the pool is not open yet"))
                );
            }
            let req = request(&early, &*pool, &input, 1_000, 1, Mode::ExactIn);
            assert!(pool.leg(&req, &early.chain(), &early.clock()).is_err());
            // The instruction the module would build.
            let mut bench = early.clone();
            let trader = bench.trader;
            let output = pair.other(&input).unwrap().mint;
            let token = dad_token::address::TOKEN_PROGRAM;
            let source = bench.fund(&trader, &input, &token, 1_000).unwrap();
            let destination = bench.fund(&trader, &output, &token, 0).unwrap();
            let swap = trade::swap_v2(
                &trade::Accounts {
                    pool: key,
                    authority: program::AUTHORITY,
                    coin_vault: on_chain.coin_vault,
                    pc_vault: on_chain.pc_vault,
                    source,
                    destination,
                    trader,
                },
                Amounts::ExactIn {
                    amount_in: 1_000,
                    min_out: 0,
                },
            );
            let why = bench
                .send(&[swap])
                .err()
                .unwrap_or_else(|| panic!("{NOT_OPEN}: the program ran it"));
            assert!(
                is_the_venues(&why, &program::PROGRAM, INVALID_STATUS),
                "{NOT_OPEN}: {why}"
            );
            println!(
                "{NOT_OPEN} at {at}, opening at {written:?}: {input}: refused by both ({why})"
            );
            refused += 1;
        }
    }
    assert_eq!(refused, 8);
    let mut open_now = fresh.clone();
    set_time(&mut open_now, opens);
    let mut ran_all = 0;
    for input in [pair.quote.mint, pair.base.mint] {
        let (amount, _) = priced(&open_now, &*pool, &input)
            .unwrap_or_else(|| panic!("{NOT_OPEN}: no swap of {input} has a price"));
        let mut bench = open_now.clone();
        held(NOT_OPEN, &case, &mut bench, &input, amount, Mode::ExactIn);
        assert_eq!(state(&bench, &key).status, 6);
        ran_all += 1;
    }
    assert_eq!(ran_all, 2);
}

/// **The fee a pool tells is the fee the program charges, and the
/// reserves it tells are the ones the program prices on.** On every pool
/// that trades, each way, at the largest size of the ladder where the
/// program's payment leaves one fee and no other: that fee is the rate
/// the opened pool tells, in basis points, of the input, rounded up to an
/// atom. The reserves the pool tells are the two the program logs: every
/// swap of this file is held to that, and here the vaults' balances are
/// another number on the pool that owes fees.
///
/// With the fee written: at the same rate over another denominator the
/// same fee; at three sevenths, which is no whole number of basis points,
/// the rate told is the next one up, and the fee charged is between it
/// and the one below.
#[test]
fn the_fee_a_pool_tells_is_the_fee_the_program_charges() {
    let (mut ran_all, mut owing) = (0, 0);
    // The fee of `amount` at `bps`, rounded up to an atom.
    let at_rate = |amount: u64, bps: u64| (u128::from(amount) * u128::from(bps)).div_ceil(10_000);
    let largest_pinned = |name: &str, case: &Case, bench: &Bench, input: &Address| {
        LADDER.into_iter().rev().find_map(|amount| {
            let pool = open(bench, case);
            quote(bench, &*pool, input, amount, Mode::ExactIn, Walk::WIDEST).ok()?;
            let mut bench = bench.clone();
            let done = held(name, case, &mut bench, input, amount, Mode::ExactIn);
            done.fee_to_the_atom.then_some((amount, done.fee))
        })
    };
    for (name, case, fresh) in trading() {
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let typed = V4Pool::at(key, &fresh.chain()).unwrap();
        let reserves = typed.tracked_reserves(&fresh.chain());
        owing += u32::from(
            reserves.is_ok_and(|told| (told.coin, told.pc) != (told.coin_vault, told.pc_vault)),
        );
        for input in [on_chain.pc_mint, on_chain.coin_mint] {
            let bps = typed.fee_bps(&input, &fresh.clock()).unwrap().unwrap();
            assert_eq!(bps, 25, "{name}");
            let Some((amount, fee)) = largest_pinned(&name, &case, &fresh, &input) else {
                continue;
            };
            assert_eq!(
                u128::from(fee),
                at_rate(amount, bps),
                "{name}: {amount} of {input}"
            );
            ran_all += 1;
        }
    }
    assert_eq!(
        (ran_all, owing),
        (6, 1),
        "swaps whose fee is the rate told, pools whose reserves are not their vaults"
    );

    let name = "raydium-v4-sol-usdc";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let pc = state(&fresh, &key).pc_mint;
    for (numerator, denominator, told) in [(1u64, 400u64, 25u64), (3, 7, 4_286), (1, 3, 3_334)] {
        let mut written = fresh.clone();
        write(&mut written, &key, 176, &numerator.to_le_bytes());
        write(&mut written, &key, 184, &denominator.to_le_bytes());
        let bps = V4Pool::at(key, &written.chain())
            .unwrap()
            .fee_bps(&pc, &written.clock())
            .unwrap()
            .unwrap();
        assert_eq!(bps, told, "{numerator}/{denominator}");
        let (amount, fee) = largest_pinned(name, &case, &written, &pc).unwrap();
        let fee = u128::from(fee);
        assert_eq!(
            fee,
            (u128::from(amount) * u128::from(numerator)).div_ceil(u128::from(denominator))
        );
        assert!(
            fee <= at_rate(amount, bps) && fee > at_rate(amount, bps - 1),
            "{numerator}/{denominator}: {fee} of {amount}"
        );
    }
}

/// **A minimum of zero is the request's, and the program takes it.** A
/// leg built for a request that asks nothing writes zero, and the program
/// runs it and pays the quote. A swap too small to pay an atom has no
/// quote, and the program refuses it whatever it is asked: nobody gives
/// its input for nothing here.
#[test]
fn a_minimum_of_zero_is_the_requests_and_the_program_takes_it() {
    let (mut paid, mut refused) = (0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let side = pair.side(&input).unwrap();
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}, asked nothing");
                let req = request(&fresh, &*pool, &input, amount, 0, Mode::ExactIn);
                assert_eq!(req.min_out(), 0);
                let leg = pool
                    .leg(&req, &fresh.chain(), &fresh.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                assert_eq!(leg.swap.data[9..17], [0; 8], "{what}");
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
                        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        paid += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let why = outcome
                            .err()
                            .unwrap_or_else(|| panic!("{what}: the program ran it"));
                        // The program's own refusal of a swap that pays
                        // nothing, not a limit of the leg's.
                        assert!(
                            is_the_venues(&why, &program::PROGRAM, PAYS_NOTHING),
                            "{what}: {why}"
                        );
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    assert_eq!(
        (paid, refused),
        (68, 16),
        "swaps asked nothing that paid the quote, and refused for paying nothing"
    );
}

/// **A swap sent alone is run with the flags its leg gives.** With the
/// wallet's token accounts there before it and nothing beside the leg, an
/// account is writable only where the swap's own instruction says so:
/// each way and in each mode the program runs it and pays the quote to the
/// atom. The pool's two vaults and the wallet's two token accounts are
/// written by every swap: with any one of them named read-only, the swap
/// is refused.
///
/// The pool's own account is written by few swaps: the first one of a
/// pool that waited, which makes it a pool that swaps, and the first one
/// a pool sees in an epoch, which writes that epoch into it. Every other
/// swap leaves the account as it was, byte for byte, and runs with it
/// named read-only. The leg names it writable always: a leg cannot know
/// it is not the first of its epoch.
#[test]
fn a_swap_sent_alone_is_run_with_the_flags_its_leg_gives() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut untouched, mut first_of_an_epoch, mut first_of_a_pool) = (0, 0, 0);
    for (name, case, fresh) in trading() {
        let pool = open(&fresh, &case);
        let key = pool.key();
        let pair = pool.pair();
        let waited = state(&fresh, &key).status == 7;
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                assert_eq!(name, "raydium-v4-one-atom");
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
            assert_eq!(writable.len(), 5, "{name}");
            assert_eq!(writable[0], key, "{name}");
            // The same leg with `account` named read-only, sent alone on
            // `bench`; the pool's account before and after where it ran.
            let read_only = |bench: &Bench, account: &Address| {
                let mut bench = bench.clone();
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
                let before = bench.account(&key).unwrap().data;
                bench
                    .run_alone(&named)
                    .map(|_| before == bench.account(&key).unwrap().data)
            };
            for account in &writable[1..] {
                let why = read_only(&fresh, account)
                    .err()
                    .unwrap_or_else(|| panic!("{name}: the swap ran with {account} read-only"));
                // The runtime's refusal of the program's call to the token
                // program with an account its caller named read-only.
                assert!(
                    why.contains(", PrivilegeEscalation) | ")
                        && why.contains(&format!(
                            "Program {} failed: Cross-program invocation with unauthorized \
                             signer or writable account",
                            program::PROGRAM
                        )),
                    "{name}: {account} read-only: {why}"
                );
                refused += 1;
            }
            if waited {
                // Its first swap makes it a pool that swaps.
                assert!(read_only(&fresh, &key).is_err(), "{name}");
                first_of_a_pool += 1;
                continue;
            }
            assert_eq!(read_only(&fresh, &key), Ok(true), "{name}");
            untouched += 1;
            // An epoch on, the swap writes the epoch into the account.
            let mut later = fresh.clone();
            let mut clock: solana_clock::Clock = later.svm.get_sysvar();
            clock.epoch += 1;
            later.svm.set_sysvar(&clock);
            assert!(read_only(&later, &key).is_err(), "{name}: an epoch on");
            let mut bench = later.clone();
            let before = bench.account(&key).unwrap().data;
            held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
            let after = bench.account(&key).unwrap().data;
            let changed: Vec<usize> = (0..before.len())
                .filter(|at| before[*at] != after[*at])
                .collect();
            assert!(
                !changed.is_empty() && changed.iter().all(|at| (736..744).contains(at)),
                "{name}: {changed:?}"
            );
            assert_eq!(
                u64::from_le_bytes(after[736..744].try_into().unwrap()),
                clock.epoch,
                "{name}"
            );
            first_of_an_epoch += 1;
        }
    }
    assert_eq!(
        (ran_all, refused),
        (24, 48),
        "swaps sent alone, and refused with an account read-only"
    );
    assert_eq!(
        (untouched, first_of_an_epoch, first_of_a_pool),
        (8, 8, 4),
        "swaps that left the pool's account as it was, that wrote the epoch, that wrote the status"
    );
}

/// **A frozen vault stops the pool, for the module and for the
/// program.** The coin of the recorded pool has a freeze authority, and
/// the pool's vault of it is frozen on chain: there is no quote either
/// way, and the program refuses the leg, which the module builds without
/// reading a vault. With the vault written thawed the pool trades, to the
/// atom; and a recorded pool with either vault written frozen does not.
#[test]
fn a_frozen_vault_is_refused_by_both() {
    let (_, case, fresh) = recorded(FROZEN).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    let frozen = |bench: &Bench, vault: &Address| bench.account(vault).unwrap().data[108] == 2;
    assert!(frozen(&fresh, &on_chain.coin_vault) && !frozen(&fresh, &on_chain.pc_vault));
    let pool = open(&fresh, &case);
    let pair = pool.pair();
    let mut refused = 0;
    let stopped = Err(Refusal::Inactive("a vault of the pool is frozen"));
    for input in [pair.quote.mint, pair.base.mint] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                quote(&fresh, &*pool, &input, 1_000, mode, Walk::WIDEST),
                stopped
            );
        }
        // An amount the pool pays something for, thawed: the swap gets as
        // far as the frozen vault.
        let mut thawed = fresh.clone();
        write(&mut thawed, &on_chain.coin_vault, 108, &[1]);
        let (amount, _) = priced(&thawed, &*pool, &input).unwrap();
        let what = format!("{FROZEN}: {input}");
        let why = refused_as_written(
            &what,
            &case,
            &fresh,
            &fresh,
            &input,
            amount,
            By::Code(TOKEN_PROGRAM, FROZEN_ACCOUNT),
        );
        assert!(
            is_the_venues(&why, &TOKEN_PROGRAM, FROZEN_ACCOUNT),
            "{what}: {why}"
        );
        println!("{what}: refused by both ({why})");
        refused += 1;
    }
    let mut thawed = fresh.clone();
    write(&mut thawed, &on_chain.coin_vault, 108, &[1]);
    let mut ran_all = 0;
    for input in [pair.quote.mint, pair.base.mint] {
        let (amount, _) = priced(&thawed, &*pool, &input)
            .unwrap_or_else(|| panic!("{FROZEN}: no swap of {input} has a price"));
        let mut bench = thawed.clone();
        held(FROZEN, &case, &mut bench, &input, amount, Mode::ExactIn);
        ran_all += 1;
    }
    // Either vault of a pool that trades, written frozen.
    let name = "raydium-v4-coin-sol";
    let (_, case, fresh) = recorded(name).remove(0);
    let on_chain = state(&fresh, &pool_of(&case));
    let pool = open(&fresh, &case);
    for vault in [on_chain.coin_vault, on_chain.pc_vault] {
        let mut written = fresh.clone();
        write(&mut written, &vault, 108, &[2]);
        for input in [on_chain.pc_mint, on_chain.coin_mint] {
            assert_eq!(
                quote(
                    &written,
                    &*pool,
                    &input,
                    1_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                stopped
            );
            let what = format!("{name}, {vault} frozen: {input}");
            let why = refused_as_written(
                &what,
                &case,
                &fresh,
                &written,
                &input,
                1_000_000,
                By::Code(TOKEN_PROGRAM, FROZEN_ACCOUNT),
            );
            assert!(
                is_the_venues(&why, &TOKEN_PROGRAM, FROZEN_ACCOUNT),
                "{what}: {why}"
            );
            println!("{what}: refused by both ({why})");
            refused += 1;
        }
    }
    assert_eq!((ran_all, refused), (2, 6));
}

/// **A pool made with another nonce trades under the authority of that
/// nonce.** Every pool found on chain was made with the nonce whose
/// authority is the module's constant. The state is written: another
/// nonce in the pool's account, and the pool's two vaults handed to the
/// authority that nonce gives. The module names that authority, and the
/// program runs the swap and pays the quote to the atom, also from the
/// pool opened at the first nonce and opened again at the second; with
/// the vaults left to the first authority, the program refuses it.
#[test]
fn a_pool_of_another_nonce_trades_under_its_own_authority() {
    let name = "raydium-v4-ray-sol";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    assert_eq!(on_chain.nonce, program::AUTHORITY_NONCE);
    let nonce = (0..program::AUTHORITY_NONCE)
        .rev()
        .find(|nonce| program::authority(*nonce).is_some())
        .unwrap();
    let authority = program::authority(nonce).unwrap();
    assert_ne!(authority, program::AUTHORITY);
    let mut renonced = fresh.clone();
    write(&mut renonced, &key, 8, &nonce.to_le_bytes());
    let mut handed = renonced.clone();
    for vault in [on_chain.coin_vault, on_chain.pc_vault] {
        write(&mut handed, &vault, 32, authority.as_ref());
    }
    let (mut ran_all, mut refused) = (0, 0);
    // The pool opened at the first nonce, opened again at the second: it
    // does not keep the first authority.
    let reopened = open(&fresh, &case)
        .reopen(&handed.chain())
        .expect("a pool opened again")
        .unwrap();
    for input in [on_chain.pc_mint, on_chain.coin_mint] {
        let pool = open(&handed, &case);
        let req = request(&handed, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
        let leg = pool.leg(&req, &handed.chain(), &handed.clock()).unwrap();
        assert_eq!(leg.swap.accounts[2].pubkey, authority, "{name}");
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let mut bench = handed.clone();
            held(name, &case, &mut bench, &input, 1_000_000, mode);
            let mut bench = handed.clone();
            held_on(
                name, &case, &mut bench, &*reopened, &input, 1_000_000, mode, false,
            );
            ran_all += 2;
        }
        // The vaults still the first authority's: there is no quote, and
        // the program does not sign for them as the nonce's.
        let what = format!("{name}, nonce {nonce}, the vaults not handed over: {input}");
        let pool = open(&renonced, &case);
        assert_eq!(
            quote(
                &renonced,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST
            ),
            Err(Refusal::Degenerate(
                "a vault of the pool is not its authority's"
            )),
            "{what}"
        );
        let mut bench = renonced.clone();
        let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
        let sent = swap(&mut bench, &*pool, &req).unwrap();
        let why = sent
            .outcome
            .err()
            .unwrap_or_else(|| panic!("{what}: the program ran it"));
        // The program signs as the authority of the nonce its account
        // states, and the token program refuses it as the vaults' owner
        // (`OwnerMismatch`).
        assert!(
            is_the_venues(&why, &TOKEN_PROGRAM, 4),
            "{what}: not the token program's refusal of the owner: {why}"
        );
        println!("{what}: refused by both ({why})");
        refused += 1;
    }
    assert_eq!((ran_all, refused), (8, 2));
    // A nonce that gives the program no address is no pool's.
    let mut none = fresh.clone();
    write(&mut none, &key, 8, &255u64.to_le_bytes());
    assert_eq!(
        MODULE.open(&Candidate::account(key), &none.chain()).err(),
        Some(Refusal::Degenerate(
            "the pool's nonce gives its vaults no authority"
        ))
    );
}

/// **What the creation of a token account burns beside a swap is not in
/// the leg's number, and is in the transaction's.** A leg declares its
/// swap. The transaction that carries it also asks for the wallet's two
/// token accounts, with an instruction that burns whether it creates the
/// account or finds it there: on every pool that trades, each way, a
/// first swap creates the account of the output and finds the one of the
/// input, and a second finds both. `dad-tx` counts each of those
/// instructions by what it meets and by its address's bump, and every one
/// of these transactions is within the limit it declares, where the two
/// creations of a second swap burn more than a limit from the leg alone
/// has room for.
#[test]
fn a_token_accounts_creation_burns_beside_the_swap_and_outside_its_number() {
    // The least and the most a creation burnt where it found its account,
    // and where it created it; and how far under what `dad-tx` declares
    // for it one burnt, at the most.
    let (mut found, mut made) = ((u64::MAX, 0u64), (u64::MAX, 0u64));
    let (mut found_all, mut made_all, mut over, mut past_the_legs_own) = (0, 0, 0, 0);
    let mut furthest_under = 0;
    for (name, case, fresh) in trading() {
        let pair = open(&fresh, &case).pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let mut bench = fresh.clone();
            for round in 0..2 {
                let pool = open(&bench, &case);
                let Some((amount, quoted)) = priced(&bench, &*pool, &input) else {
                    assert_eq!(name, "raydium-v4-one-atom");
                    continue;
                };
                let req = request(&bench, &*pool, &input, amount, quoted, Mode::ExactIn);
                let leg = pool
                    .leg(&req, &bench.chain(), &bench.clock())
                    .unwrap_or_else(|decline| panic!("{name}: {decline}"));
                let destination_there = bench.account(&leg.destination).is_some();
                assert_eq!(destination_there, round == 1, "{name}");
                one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                    .unwrap_or_else(|why| panic!("{name}: an atom short: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{name}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
                // Held to every point, the compute among them, with both
                // accounts there as with one to create.
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted))
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
                // The limit, the two creations in the leg's order, the swap.
                let units = &ran.outcome.units;
                assert_eq!((units.len(), ran.leg.token_accounts.len()), (4, 2));
                assert_eq!(ran.creation_units(), Some(&units[1..3]), "{name}");
                assert_eq!(ran.created(), usize::from(!destination_there), "{name}");
                for ((account, creation), burnt) in ran
                    .leg
                    .token_accounts
                    .iter()
                    .zip(&ran.creations)
                    .zip(&units[1..3])
                {
                    let there = account.address != ran.leg.destination || destination_there;
                    // What the bench told `dad-tx` of the instruction is
                    // what it met.
                    assert_eq!(
                        matches!(creation, Creation::Found { .. }),
                        there,
                        "{name}: {creation:?}"
                    );
                    assert!(
                        there
                            || *creation
                                == Creation::Made {
                                    bump: creation.bump(),
                                    token_program: TOKEN_PROGRAM
                                },
                        "{name}: {creation:?}"
                    );
                    let (range, count) = if there {
                        (&mut found, &mut found_all)
                    } else {
                        (&mut made, &mut made_all)
                    };
                    *range = (range.0.min(*burnt), range.1.max(*burnt));
                    *count += 1;
                    furthest_under = furthest_under.max(u64::from(creation.units()) - burnt);
                }
                // With both accounts there, the two creations burn more
                // than the margin over the leg's number leaves: the same
                // transaction is past a limit declared from the leg alone.
                let beside = units[1] + units[2];
                let margin = u64::from(ran.leg.compute_units) / 5;
                over += u32::from(destination_there && beside > margin);
                let (alone, _) =
                    compute_limit(&[LegUnits::Model(ran.leg.compute_units)], &[]).unwrap();
                past_the_legs_own += u32::from(
                    destination_there && ran.outcome.compute_units + 300 > u64::from(alone),
                );
                println!(
                    "{name}: {input}, round {round}: the creations burnt {} and {}, the swap {}",
                    units[1],
                    units[2],
                    ran.leg_units()
                );
            }
        }
    }
    println!(
        "a creation that found its account burnt {} to {}, one that created it {} to {}; the \
         furthest under what is declared for it, {furthest_under}",
        found.0, found.1, made.0, made.1
    );
    assert_eq!(
        (found_all, made_all, over, past_the_legs_own),
        (36, 12, 12, 12),
        "creations that found the account, that created it, second swaps whose creations burnt \
         more than the leg's margin, and that are past the limit of the leg alone"
    );
    assert_eq!((found, made), ((4_338, 14_838), (13_417, 23_917)));
    // Each is declared at the highest its kind was measured at: an
    // account the wallet that pays for the transaction owns is found for
    // 175 units less than the most, and created for 110 less.
    assert_eq!(
        furthest_under, 175,
        "the furthest a creation burnt under what is declared for it"
    );
}

/// **A pool followed swap by swap is priced on what the swap before
/// left.** Four swaps one after the other, both ways: the pool is opened
/// again from the one before it at every write, answers as one opened
/// from nothing, and each swap pays its quote to the atom on the reserves
/// the program logs.
#[test]
fn a_pool_is_followed_swap_by_swap() {
    let mut ran_all = 0;
    for name in [
        "raydium-v4-coin-sol",
        "raydium-v4-fees-owed",
        "raydium-v4-waiting",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let mut bench = fresh.clone();
        let mut pool = open(&bench, &case);
        let pair = pool.pair();
        let mut last = None;
        for (i, input) in [
            pair.quote.mint,
            pair.quote.mint,
            pair.base.mint,
            pair.quote.mint,
        ]
        .into_iter()
        .enumerate()
        {
            let (amount, _) = priced(&bench, &*pool, &input).unwrap();
            let amount = amount * (i as u64 + 1);
            let quoted = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
            assert_eq!(
                quoted,
                quote(
                    &bench,
                    &*open(&bench, &case),
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                "{name}: opened again and opened from nothing"
            );
            assert_ne!(Some(quoted.clone()), last, "{name}: the price moved");
            last = Some(quoted);
            // After the first swap the wallet's two token accounts are
            // there: the leg goes alone.
            held_on(
                name,
                &case,
                &mut bench,
                &*pool,
                &input,
                amount,
                Mode::ExactIn,
                i > 0,
            );
            pool = pool
                .reopen(&bench.chain())
                .expect("the module opens a pool again")
                .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 12);
}

/// **The largest input a vault can take is priced and paid.** The coin
/// vault of the recorded pool holds nine hundred quadrillion atoms. An
/// input that brings it to the most a balance can be is priced, and the
/// program pays the quote to the atom. One atom more has no price: no
/// wallet can hold it on a chain, where a mint's balances add up to its
/// supply. The token program of the cases does not check, and lets the
/// balance wrap: the bench runs what the module refuses.
#[test]
fn the_largest_input_a_vault_can_take_is_priced_and_paid() {
    let name = "raydium-v4-huge-coin";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    let vault = balance(&fresh, &on_chain.coin_vault);
    assert!(vault > 800_000_000_000_000_000);
    let most = u64::MAX - vault;
    let mut bench = fresh.clone();
    held(
        name,
        &case,
        &mut bench,
        &on_chain.coin_mint,
        most,
        Mode::ExactIn,
    );
    assert_eq!(balance(&bench, &on_chain.coin_vault), u64::MAX);
    let pool = open(&fresh, &case);
    assert_eq!(
        quote(
            &fresh,
            &*pool,
            &on_chain.coin_mint,
            most + 1,
            Mode::ExactIn,
            Walk::WIDEST
        ),
        Err(Refusal::NoDepth)
    );
    let mut bench = fresh.clone();
    let req = request(
        &bench,
        &*pool,
        &on_chain.coin_mint,
        most + 1,
        1,
        Mode::ExactIn,
    );
    let sent = swap(&mut bench, &*pool, &req).unwrap();
    assert!(sent.outcome.is_ok(), "the token program refused the wrap");
    assert_eq!(balance(&bench, &on_chain.coin_vault), 0);
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_pumpfun::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_clmm::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("raydium-v4-sol-usdc").remove(0);
    let key = pool_of(&case);
    let account = &case.accounts[&key];
    let roles: Vec<(Address, Role)> = registry
        .roles(&account.owner, &account.data)
        .map(|(venue, role)| (venue.info().program, role))
        .collect();
    assert_eq!(roles, [(program::PROGRAM, Role::Pool)]);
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
    assert_eq!(images, 36, "images held to the chain's");
    // And the other way: a build the module says it was proved against is
    // one a case ran. A list longer than the cases says more than was
    // proved.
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

/// **A vault of another mint stops the pool, for the module and for the
/// program.** Either vault of two recorded pools is written as a token
/// account of the pool's other mint, or of a mint that is none of the
/// pool's: there is no quote either way, and the program refuses the
/// swap built while the pool traded with its own error for it.
#[test]
fn a_vault_of_another_mint_is_refused_by_both() {
    let stranger = Address::new_from_array([3; 32]);
    let mut refused = 0;
    for name in ["raydium-v4-waiting", "raydium-v4-sol-usdc"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        for (vault, mint) in [
            (on_chain.coin_vault, on_chain.pc_mint),
            (on_chain.coin_vault, stranger),
            (on_chain.pc_vault, on_chain.coin_mint),
            (on_chain.pc_vault, stranger),
        ] {
            let mut written = fresh.clone();
            write(&mut written, &vault, 0, mint.as_ref());
            let pool = open(&written, &case);
            for input in [on_chain.pc_mint, on_chain.coin_mint] {
                let what = format!("{name}, {vault} of {mint}: {input}");
                let (amount, _) = priced(&fresh, &*open(&fresh, &case), &input).unwrap();
                assert_eq!(
                    quote(
                        &written,
                        &*pool,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST
                    ),
                    Err(Refusal::Degenerate(
                        "a vault of the pool is of another mint"
                    )),
                    "{what}"
                );
                let why = refused_as_written(
                    &what,
                    &case,
                    &fresh,
                    &written,
                    &input,
                    amount,
                    By::Code(program::PROGRAM, INVALID_USER_TOKEN),
                );
                assert!(
                    is_the_venues(&why, &program::PROGRAM, INVALID_USER_TOKEN),
                    "{what}: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 16);
}

/// **A pool of one mint on both sides is no pool, for the module and for
/// the program.** The recorded pool is written with its coin's mint as
/// its pc's, and its pc vault as an account of that mint: the module does
/// not open it, and the program refuses the swap built while the pool
/// traded with its own error for it.
#[test]
fn a_pool_of_one_mint_is_refused_by_both() {
    let name = "raydium-v4-waiting";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    let mut written = fresh.clone();
    write(&mut written, &key, 432, on_chain.coin_mint.as_ref());
    write(
        &mut written,
        &on_chain.pc_vault,
        0,
        on_chain.coin_mint.as_ref(),
    );
    assert_eq!(
        MODULE
            .open(&Candidate::account(key), &written.chain())
            .err(),
        Some(Refusal::Degenerate("the pool's two mints are one"))
    );
    let mut refused = 0;
    for input in [on_chain.pc_mint, on_chain.coin_mint] {
        let what = format!("{name}, one mint: {input}");
        let (amount, _) = priced(&fresh, &*open(&fresh, &case), &input).unwrap();
        let why = refused_as_written(
            &what,
            &case,
            &fresh,
            &written,
            &input,
            amount,
            By::Code(program::PROGRAM, ONE_MINT),
        );
        assert!(
            is_the_venues(&why, &program::PROGRAM, ONE_MINT),
            "{what}: {why}"
        );
        refused += 1;
    }
    assert_eq!(refused, 2);
}
