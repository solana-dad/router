//! **The Raydium CLMM module against Raydium's program.**
//!
//! Every recorded pool is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, Without, WALLETS};
use dad_conformance::proof::{
    self, creations, creations_burn_to_the_unit, is_an_error_of, is_the_venues,
    moves_what_the_leg_says, names, one_atom_short, quote, recorded, request, swap,
    trades_by_its_bytes, unaccounted, with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::compute;
use dad_tx::budget::{compute_limit, LegUnits, Source, COMPUTE_UNITS_MOST};
use dad_tx::wire::MAX_BYTES_V0;
use dad_venue::{
    check, AccountMeta, Address, Candidate, Leg, Mode, Pool, Query, Refusal, Role, Venue, Walk,
};
use dad_venue_raydium_clmm::accounts::{PoolState, TickArray};
use dad_venue_raydium_clmm::tick::sqrt_price_at_tick;
use dad_venue_raydium_clmm::MODULE;

const CASES: &str = "raydium-clmm-";

/// The amounts every pool is asked for, each way: from an atom to more
/// than any of the recorded pools holds.
const LADDER: [u64; 8] = [
    1,
    1_000,
    100_000,
    10_000_000,
    1_000_000_000,
    20_000_000_000,
    500_000_000_000,
    10_000_000_000_000,
];

/// A wallet that is not the bench's trader.
const ANOTHER: Address = Address::new_from_array([0xA7; 32]);

/// The program's own errors for a swap past its limit, by their numbers
/// and the names its log gives them: an exact-in swap that would pay
/// less than its minimum (`TooLittleOutputReceived`), and a pinned output
/// that would take more than its maximum (`TooMuchInputPaid`).
const TOO_LITTLE_PAID: u32 = 6_018;
const TOO_MUCH_TAKEN: u32 = 6_019;

/// The program's own errors for a swap it refuses, by their numbers and
/// the names its log gives them: an amount the pool's liquidity cannot
/// fill (`LiquidityInsufficient`), an amount too small to pay an atom
/// (`TooSmallInputOrOutputAmount`), a swap past the tick arrays its leg
/// names (`NotEnoughTickArrayAccount`), a pool whose swaps are disabled
/// (`NotApproved`); and a pool not open yet, by the framework the program
/// is written in (`RequireGtViolated`).
const CANNOT_FILL: u32 = 6_016;
const TOO_SMALL: u32 = 6_022;
/// And an input a mint's transfer fee leaves nothing of
/// (`ZeroAmountSpecified`).
const NOTHING_LEFT: u32 = 6_020;
const PAST_THE_ARRAYS: u32 = 6_023;
const NOT_APPROVED: u32 = 6_000;
const NOT_OPEN_YET: u32 = 2_505;
/// And for a swap that needs the pool's bitmap extension and is not given
/// it (`MissingTickArrayBitmapExtensionAccount`).
const NO_EXTENSION: u32 = 6_035;

/// **What every swap is held to** ([`proof::holds`]), **and what a swap of
/// this venue is held to besides**: its leg declares no less than its
/// instructions burnt, and each of its transfers burnt no more than its
/// mint's number.
fn holds(
    bench: &Bench,
    case: &Case,
    pool: &dyn Pool,
    req: &dad_venue::LegReq,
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
    transfers_burn_what_their_mints_say(bench, pool, req, ran)
}

/// **The transfers of a swap burnt no more than what `dad-token` reads
/// off their mints.** A swap moves the input from the trader's account to
/// the pool's vault and then the output from the other vault to the
/// recipient's, each with a call of its mint's token program, and none
/// of an amount of nothing; and calls no token program else. A transfer
/// under SPL Token burns its mint's number to the unit; under Token-2022
/// no more, and less where an account carries fewer extensions than an
/// associated account does: the pool's vaults are its own.
fn transfers_burn_what_their_mints_say(
    bench: &Bench,
    pool: &dyn Pool,
    req: &dad_venue::LegReq,
    ran: &Ran,
) -> Result<(), String> {
    let pair = pool.pair();
    let number = |mint: &Address| -> Result<(Address, u64), String> {
        let side = pair.side(mint).ok_or("a mint not the pool's")?;
        let account = bench
            .account(mint)
            .ok_or_else(|| format!("{mint}: no mint"))?;
        let units = compute::transfer_units(mint, &account.data, &side.token_program)
            .map_err(|e| format!("{mint}: {e}"))?;
        Ok((side.token_program, u64::from(units)))
    };
    let calls = ran.outcome.token_calls();
    let declared = [number(&req.input)?, number(&req.output)?];
    if calls.is_empty() || calls.len() > declared.len() {
        return Err(format!(
            "the swap made {} calls of a token program, and its leg declares two transfers",
            calls.len()
        ));
    }
    for ((program, burnt), (its, number)) in calls.iter().zip(declared) {
        let held = *program == its
            && if its == TOKEN_2022_PROGRAM {
                *burnt <= number
            } else {
                *burnt == number
            };
        if !held {
            return Err(format!(
                "a transfer under {program} burnt {burnt}, and its mint's number under {its} is \
                 {number}"
            ));
        }
    }
    Ok(())
}

/// The pools of a case: the accounts the module calls a pool.
fn pools(case: &Case, bench: &Bench) -> Vec<Arc<dyn Pool>> {
    let info = MODULE.info();
    let found: Vec<Arc<dyn Pool>> = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| {
            MODULE
                .open(&Candidate::account(*key), &bench.chain())
                .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
        })
        .collect();
    assert!(!found.is_empty(), "a case with no pool");
    found
}

fn mints(pool: &dyn Pool) -> [Address; 2] {
    let pair = pool.pair();
    [pair.base.mint, pair.quote.mint]
}

/// **What the program says a swap did**, read from the event it logs for
/// the one swap of a transaction (`SwapEvent`): after its eight bytes the
/// pool, the signer and the two token accounts; the amount of token 0 and
/// its transfer fee, the same of token 1; the direction, the price, the
/// liquidity and the tick the swap left; and, last, the fee it charged in
/// token 0 and in token 1.
struct SwapEvent {
    pool: Address,
    amounts: [u64; 2],
    transfer_fees: [u64; 2],
    zero_for_one: bool,
    fees: [u64; 2],
}

fn swap_event(logs: &[String]) -> SwapEvent {
    // The first eight bytes of the SHA-256 of `event:SwapEvent`.
    const SWAP_EVENT: [u8; 8] = [64, 198, 205, 232, 38, 8, 113, 226];
    let mut events = logs
        .iter()
        .filter_map(|line| line.strip_prefix("Program data: "))
        .filter_map(dad_conformance::rpc::unbase64)
        .filter(|data| data.len() > 8 && data[..8] == SWAP_EVENT);
    let data = events.next().expect("no event of a swap in the logs");
    assert!(events.next().is_none(), "two swaps in one transaction");
    assert_eq!(
        data.len(),
        221,
        "the event of a swap, as this build logs it"
    );
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    SwapEvent {
        pool: Address::new_from_array(data[8..40].try_into().unwrap()),
        amounts: [word(136), word(152)],
        transfer_fees: [word(144), word(160)],
        zero_for_one: data[168] != 0,
        fees: [word(205), word(213)],
    }
}

/// What a pool's account counts of the fees it charged, for token 0 and
/// token 1: the protocol's share (bytes 309 and 317), the fund's (1,064
/// and 1,072), and what a unit of liquidity earned, in Q64.64 (277 and
/// 293).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Counted {
    protocol: [u64; 2],
    fund: [u64; 2],
    growth: [u128; 2],
}

fn counted(bench: &Bench, pool: &Address) -> Counted {
    let data = bench.account(pool).unwrap().data;
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    let wide = |at: usize| u128::from_le_bytes(data[at..at + 16].try_into().unwrap());
    Counted {
        protocol: [word(309), word(317)],
        fund: [word(1_064), word(1_072)],
        growth: [wide(277), wide(293)],
    }
}

/// **The fee a quote states is the fee the program charged**, for a swap
/// `ran` at that quote on `pool`, whose account counted `was` before it.
///
/// The program says what it charged in the event it logs, read as this
/// swap's by its pool, its direction and its two amounts, which with what
/// each mint withheld are what the trader gave and received: the fee in the quote's mint is the
/// quote's, to the atom, and there is none in the other token. The pool's
/// account says the same: of the other token it counted nothing; of the
/// fee's token the protocol's and the fund's shares, at the rates of the
/// pool's config, are their parts of that fee, rounded down once for each
/// turn and each fill of a tick's orders the fee was charged on, so at
/// most an atom short of them each time but the first.
fn the_fee_is_the_programs(
    what: &str,
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    was: &Counted,
    quoted: &dad_venue::Quoted,
    ran: &Ran,
) {
    let event = swap_event(&ran.outcome.logs);
    let pair = pool.pair();
    let given = (-ran.outcome.token_delta(&ran.leg.source)) as u64;
    let received = ran.outcome.token_delta(&ran.leg.destination) as u64;
    assert_eq!(event.pool, pool.key(), "{what}: the event's pool");
    assert_eq!(
        event.zero_for_one,
        *input == pair.base.mint,
        "{what}: the event's direction"
    );
    // The event's input is what reached the pool's vault, the input's
    // mint having withheld its fee on the way; its output is what the
    // trader received, the output's mint's fee said beside it.
    let (into, out_of) = if event.zero_for_one { (0, 1) } else { (1, 0) };
    assert_eq!(
        [
            event.amounts[into] + event.transfer_fees[into],
            event.amounts[out_of],
        ],
        [given, received],
        "{what}: the event's amounts and what each mint withheld against what the trader \
         gave and received"
    );
    let side = usize::from(quoted.fee_mint == pair.quote.mint);
    assert!(
        quoted.fee_mint == pair.base.mint || side == 1,
        "{what}: the fee's mint is the pool's"
    );
    let mut fees = [0; 2];
    fees[side] = quoted.fee_amount;
    assert_eq!(
        event.fees, fees,
        "{what}: the fee the program says it charged, in token 0 and token 1, against the quote's"
    );
    let is = counted(bench, &pool.key());
    let other = 1 - side;
    assert_eq!(
        (is.protocol[other], is.fund[other], is.growth[other]),
        (was.protocol[other], was.fund[other], was.growth[other]),
        "{what}: the pool counted a fee in the other token"
    );
    let config = bench
        .account(&Address::new_from_array(
            bench.account(&pool.key()).unwrap().data[9..41]
                .try_into()
                .unwrap(),
        ))
        .unwrap()
        .data;
    let rate = |at: usize| u128::from(u32::from_le_bytes(config[at..at + 4].try_into().unwrap()));
    let pieces = 2 * u128::from(quoted.walk_steps.unwrap_or(0));
    for (share, rate, was, is) in [
        ("protocol", rate(43), was.protocol[side], is.protocol[side]),
        ("fund", rate(53), was.fund[side], is.fund[side]),
    ] {
        let whole = u128::from(quoted.fee_amount) * rate / 1_000_000;
        let moved = u128::from(is - was);
        assert!(
            moved <= whole && moved + pieces.saturating_sub(1) >= whole,
            "{what}: the {share}'s share counted {moved} of a fee of {}, whose share at \
             {rate} millionths is {whole}, over at most {pieces} pieces",
            quoted.fee_amount
        );
    }
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way and as wide as a walk goes, and every
/// account a leg names, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let what = format!("{name}: {input}");
                let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
                read += reads.len();
                assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
                for amount in LADDER {
                    let Ok(quoted) =
                        quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    else {
                        continue;
                    };
                    let req = request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                    let leg = pool
                        .leg(&req, &fresh.chain(), &fresh.clock())
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let keys = names(&leg);
                    named += keys.len();
                    assert_eq!(unaccounted(&case, &fresh, keys), [], "{what}: named");
                }
            }
        }
    }
    assert_eq!((read, named), (91, 1_389), "accounts read, accounts named");
}

/// The cases recorded with every wallet of the bench's token accounts, as
/// the recorder now reads them.
fn every_wallet(name: &str) -> bool {
    name == "raydium-clmm-transfer-fee"
}

/// **An amount of `input` the pool quotes** exact-in: ten million atoms,
/// or a thousand and a million times as many where they buy nothing of a
/// mint worth far more.
fn an_amount_it_quotes(bench: &Bench, pool: &dyn Pool, input: &Address) -> u64 {
    [10_000_000u64, 10_000_000_000, 10_000_000_000_000]
        .into_iter()
        .find(|&amount| quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST).is_ok())
        .unwrap_or(10_000_000)
}

/// **What the cases do not account for.** The four cases recorded first
/// were recorded for the bench's first wallet alone: a leg for another of
/// its wallets names that wallet's two token accounts, which no case holds
/// or lists as absent, and nothing else the case does not account for. No
/// proof trades as another wallet on these cases. The case of a mint that
/// withholds was recorded for every wallet, as the tool now records: a leg
/// for another wallet names nothing it does not account for.
#[test]
fn a_case_accounts_for_the_first_wallets_swaps_alone() {
    let (mut legs, mut not_accounted_for) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for amount in LADDER {
                    let Ok(quoted) =
                        quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    else {
                        continue;
                    };
                    for who in 1..WALLETS {
                        let bench = fresh.as_wallet(who);
                        let what = format!("{name}: {amount} of {input}, wallet {who}");
                        let req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        let leg = pool
                            .leg(&req, &bench.chain(), &bench.clock())
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                        let mut missing = unaccounted(&case, &fresh, names(&leg));
                        missing.sort();
                        missing.dedup();
                        let mut own = vec![leg.source, leg.destination];
                        own.sort();
                        // A case recorded for every wallet of the bench
                        // accounts for their token accounts too.
                        assert!(
                            missing == own || (missing.is_empty() && every_wallet(&name)),
                            "{what}: the wallet's own two token accounts: {missing:?}"
                        );
                        legs += 1;
                        not_accounted_for += missing.len();
                    }
                }
            }
        }
    }
    assert_eq!(
        (legs, not_accounted_for),
        (364, 602),
        "legs for the other wallets, token accounts of theirs no case accounts for"
    );
}

/// **Every swap the module quotes, the program pays to the atom**, each
/// way, from an atom to more than a pool holds; and nothing else of the
/// trader's moves, within the compute `dad-tx` declares from the leg.
///
/// A walk of so many turns that `dad-tx` declares it, with its margin,
/// past what a transaction has is quoted all the same, and a caller is
/// refused the transaction before it sends it. The bench sends it anyway
/// and says what the program did: see
/// `a_walk_past_the_line_runs_while_the_program_has_the_compute`.
#[test]
fn an_exact_in_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut past, mut over, mut furthest) = (0, 0, 0, 0, 0);
    let (mut long, mut fee_seen) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for amount in LADDER {
                    let what = format!("{name}: {amount} of {input}");
                    let quoted =
                        match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                            Ok(quoted) => quoted,
                            Err(refusal) => {
                                println!("{what}: refused, {refusal}");
                                refused += 1;
                                continue;
                            }
                        };
                    let mut bench = fresh.clone();
                    let mut req =
                        request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                    req.walk_steps = quoted.walk_steps;
                    let sent = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    if let Err(declared) = sent.limit(&*pool, &req) {
                        assert!(declared > COMPUTE_UNITS_MOST, "{what}: {declared}");
                        println!(
                            "{what}: {:?} turns, declared at {declared}: refused before it is \
                             sent ({})",
                            quoted.walk_steps,
                            match &sent.outcome {
                                Ok(outcome) =>
                                    format!("the program burnt {}", outcome.compute_units),
                                Err(why) => format!("the program: {why}"),
                            }
                        );
                        past += 1;
                        continue;
                    }
                    let ran = sent
                        .ran()
                        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
                    holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    the_fee_is_the_programs(
                        &what,
                        &bench,
                        &*pool,
                        &input,
                        &counted(&fresh, &pool.key()),
                        &quoted,
                        &ran,
                    );
                    assert_eq!(ran.leg.payer_rent, 0, "{what}: the venue charges no rent");
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.destination),
                        i128::from(quoted.amount),
                        "{what}: received against the quote"
                    );
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.source),
                        -i128::from(amount),
                        "{what}: given"
                    );
                    // The fee is taken from the mint the quote says: the
                    // pool counts the share it keeps of a fee per token,
                    // and only that token's count moved.
                    let kept = |bench: &Bench| {
                        let data = bench.account(&pool.key()).unwrap().data;
                        let at =
                            |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
                        let token_0 = Address::new_from_array(data[73..105].try_into().unwrap());
                        if quoted.fee_mint == token_0 {
                            (at(1_064), at(1_072))
                        } else {
                            (at(1_072), at(1_064))
                        }
                    };
                    let (was, is) = (kept(&fresh), kept(&bench));
                    assert!(is.0 >= was.0 && is.1 == was.1, "{what}: {was:?} {is:?}");
                    assert!(quoted.fee_amount > 0, "{what}: a swap with no fee");
                    fee_seen += usize::from(is.0 > was.0);
                    // The pool's descriptor and what its quotes and legs
                    // do are one story, on the state the program ran on.
                    check::descriptor(
                        &MODULE,
                        &*pool,
                        &req,
                        &ANOTHER,
                        &fresh.chain(),
                        &fresh.clock(),
                    )
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                    // And one atom more than the quote is not paid.
                    one_atom_short(&fresh, &*pool, &req, TOO_LITTLE_PAID)
                        .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
                    if ran.over_declared_permille() > 0 {
                        over += 1;
                        furthest = furthest.max(ran.over_declared_permille());
                    }
                    if ran.outcome.bytes > MAX_BYTES_V0 {
                        long += 1;
                    }
                    println!(
                        "{what}: {} out, {} turns, leg declared {} and burnt {}",
                        quoted.amount,
                        quoted.walk_steps.map_or("?".into(), |n| n.to_string()),
                        ran.leg.compute_units,
                        ran.leg_units()
                    );
                    ran_all += 1;
                }
            }
        }
    }
    println!(
        "{ran_all} exact-in swaps ran, {refused} refused, {past} declared past a transaction; \
         {over} burnt more than the leg declared, the furthest by {furthest}‰"
    );
    // The cases' own numbers: a case recorded again changes them, and so
    // does a module that answers otherwise.
    assert_eq!(
        (ran_all, refused, past, over),
        (51, 28, 1, 0),
        "ran, refused, past, over"
    );
    // A leg that names twenty tick arrays makes a transaction longer than
    // a packet in version 0 without a lookup table: the bench runs it,
    // and how a caller sends it is not the module's.
    assert_eq!(long, 11, "longer than a packet");
    // The swaps large enough for the pool's share of the fee to be an
    // atom.
    assert_eq!(
        fee_seen, 41,
        "swaps whose fee the pool was seen to keep a share of"
    );
}

/// **What the module refuses, the program refuses**: an amount the module
/// says the pool cannot fill is sent all the same, for one atom of
/// output, and the program refuses it with an error of its own.
///
/// Where the program gets that far. On the dense pool the two largest
/// amounts walk more turns than a transaction has compute for: the leg
/// is declared at the most there is, the program runs out before it
/// reaches the end of the pool's liquidity, and what it would have
/// answered is not shown. They are counted apart: the meter running out
/// is no refusal of the amount.
#[test]
fn what_the_module_refuses_the_program_refuses() {
    let (mut both, mut out_of_compute) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for amount in LADDER {
                    let what = format!("{name}: {amount} of {input}");
                    match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                        Ok(_) => continue,
                        Err(Refusal::NoDepth) => {}
                        Err(other) => panic!("{what}: {other}"),
                    }
                    let mut bench = fresh.clone();
                    let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                    let sent = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let why = match sent.outcome {
                        Err(why) => why,
                        Ok(outcome) => panic!(
                            "{what}: the module refuses and the program paid {}",
                            outcome.token_delta(&sent.leg.destination)
                        ),
                    };
                    if is_an_error_of(&why, &MODULE.info().program) {
                        let program = MODULE.info().program;
                        assert!(
                            is_the_venues(&why, &program, CANNOT_FILL)
                                || is_the_venues(&why, &program, TOO_SMALL)
                                || is_the_venues(&why, &program, NOTHING_LEFT),
                            "{what}: {why}"
                        );
                        println!("{what}: refused by both ({why})");
                        both += 1;
                    } else {
                        // Not the program's word: the runtime's, at the
                        // most compute a transaction has.
                        assert_eq!(
                            why,
                            format!(
                                "InstructionError(3, ProgramFailedToComplete) | Program {} \
                                 failed: exceeded CUs meter at BPF instruction",
                                MODULE.info().program
                            ),
                            "{what}"
                        );
                        assert_eq!(sent.leg.compute_units, COMPUTE_UNITS_MOST, "{what}");
                        assert_eq!(name, "raydium-clmm-sol-usdc", "{what}");
                        println!("{what}: refused by the module; the program ran out of compute");
                        out_of_compute += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        (both, out_of_compute),
        (26, 2),
        "refused by both, refused by the module where the program runs out of compute first"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, and pays exactly the output. Where the pool takes its fee from
/// the output the module does not price the swap (`unsupported`, as the
/// pool says of itself): the instruction that pins the output exists all
/// the same, and the leg is built for a caller that found the input
/// another way. Its ceiling is the request's there too: the proof finds
/// what the program takes, and holds the leg to that number one atom
/// each side.
#[test]
fn an_exact_out_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut not_priced) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for amount in [1_000u64, 100_000, 10_000_000, 1_000_000_000] {
                    let what = format!("{name}: the output of about {amount} of {input}");
                    // An output the pool pays: half of what `amount` buys.
                    let Ok(reference) =
                        quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    else {
                        continue;
                    };
                    let want = reference.amount / 2;
                    if want == 0 {
                        continue;
                    }
                    let quoted =
                        match quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST) {
                            Ok(quoted) => {
                                assert!(pool.quotes_exact_out(&input), "{what}");
                                quoted
                            }
                            Err(Refusal::Unsupported(why)) => {
                                assert!(!pool.quotes_exact_out(&input), "{what}: {why}");
                                // Built, not priced: the leg for an input
                                // found on exact-in quotes takes no more
                                // than it, and pays the output.
                                let mut bench = fresh.clone();
                                let req =
                                    request(&bench, &*pool, &input, amount, want, Mode::ExactOut);
                                let ran = swap(&mut bench, &*pool, &req)
                                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                                    .ran()
                                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                                holds(&bench, &case, &*pool, &req, &ran, (amount, want))
                                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                                assert_eq!(
                                    ran.outcome.token_delta(&ran.leg.destination),
                                    i128::from(want),
                                    "{what}: received"
                                );
                                let given = -ran.outcome.token_delta(&ran.leg.source);
                                assert!(
                                    given > 0 && given <= i128::from(amount),
                                    "{what}: gave {given}"
                                );
                                assert_eq!(
                                    ran.leg.swap.data[16..24],
                                    amount.to_le_bytes(),
                                    "{what}: the most the leg lets the program take"
                                );
                                // The ceiling is the request's, where the
                                // program reads it: allowed exactly what
                                // the swap takes it runs and takes that,
                                // and allowed one atom less it is refused.
                                let given = given as u64;
                                let exact =
                                    request(&fresh, &*pool, &input, given, want, Mode::ExactOut);
                                one_atom_short(&fresh, &*pool, &exact, TOO_MUCH_TAKEN)
                                    .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
                                let mut bench = fresh.clone();
                                let ran = swap(&mut bench, &*pool, &exact)
                                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                                    .ran()
                                    .unwrap_or_else(|why| panic!("{what}: at its ceiling: {why}"));
                                holds(&bench, &case, &*pool, &exact, &ran, (given, want))
                                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                                assert_eq!(
                                    ran.leg.swap.data[16..24],
                                    given.to_le_bytes(),
                                    "{what}: the ceiling in the instruction"
                                );
                                assert_eq!(
                                    (
                                        ran.outcome.token_delta(&ran.leg.source),
                                        ran.outcome.token_delta(&ran.leg.destination)
                                    ),
                                    (-i128::from(given), i128::from(want)),
                                    "{what}: at its ceiling"
                                );
                                not_priced += 1;
                                continue;
                            }
                            Err(other) => panic!("{what}: {other}"),
                        };
                    let mut bench = fresh.clone();
                    let mut req =
                        request(&bench, &*pool, &input, quoted.amount, want, Mode::ExactOut);
                    req.walk_steps = quoted.walk_steps;
                    let ran = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                        .ran()
                        .unwrap_or_else(|why| {
                            panic!("{what}: {want} for {}: {why}", quoted.amount)
                        });
                    holds(&bench, &case, &*pool, &req, &ran, (quoted.amount, want))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    the_fee_is_the_programs(
                        &what,
                        &bench,
                        &*pool,
                        &input,
                        &counted(&fresh, &pool.key()),
                        &quoted,
                        &ran,
                    );
                    assert_eq!(
                        ran.leg.amount_in_at, None,
                        "{what}: a pinned output goes verbatim"
                    );
                    assert_eq!(
                        ran.leg.swap.data[16..24],
                        quoted.amount.to_le_bytes(),
                        "{what}: the most the leg lets the program take"
                    );
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.destination),
                        i128::from(want),
                        "{what}: received"
                    );
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.source),
                        -i128::from(quoted.amount),
                        "{what}: given against the quote"
                    );
                    // Allowed one atom less than it takes, it is refused.
                    one_atom_short(&fresh, &*pool, &req, TOO_MUCH_TAKEN)
                        .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
                    ran_all += 1;
                }
            }
        }
    }
    println!("{ran_all} exact-out swaps ran, {not_priced} built and not priced");
    assert_eq!((ran_all, not_priced), (25, 9), "ran, built and not priced");
}

/// **A minimum of zero.** The program runs a swap whose minimum is zero,
/// each way on every pool, and pays what the module quoted: the minimum
/// of an exact-in leg is the request's, zero included, and no leg asks an
/// atom the request did not.
#[test]
fn the_program_runs_a_swap_at_a_minimum_of_zero() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let amount = 10_000_000;
                let what = format!("{name}: {amount} of {input} at any price");
                let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let mut bench = fresh.clone();
                // A slippage of the whole: the request's minimum is zero.
                let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                req.slippage_bps = 10_000;
                req.walk_steps = quoted.walk_steps;
                assert_eq!(req.min_out(), 0, "{what}");
                // At its quote, asked one atom more, it is refused.
                let mut at_quote =
                    request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                at_quote.walk_steps = quoted.walk_steps;
                one_atom_short(&bench, &*pool, &at_quote, TOO_LITTLE_PAID)
                    .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(ran.leg.swap.data[16..24], 0u64.to_le_bytes(), "{what}");
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                the_fee_is_the_programs(
                    &what,
                    &bench,
                    &*pool,
                    &input,
                    &counted(&fresh, &pool.key()),
                    &quoted,
                    &ran,
                );
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(quoted.amount),
                    "{what}: received against the quote"
                );
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 9, "swaps run at a minimum of zero");
}

/// The tick arrays among `keys`: the venue's arrays on the bench that are
/// as long as one.
fn tick_arrays(bench: &Bench, keys: &[Address]) -> usize {
    keys.iter()
        .filter(|key| {
            bench.account(key).is_some_and(|account| {
                MODULE.info().role(&account.owner, &account.data) == Some(Role::Array)
                    && account.data.len() == 10_240
            })
        })
        .count()
}

/// **A quote walks exactly the arrays its leg names.** With one array
/// allowed, a swap that fits it pays the same as with all of them; one
/// that does not fit is refused by the module, and the program, given the
/// leg with that one array, refuses it too.
#[test]
fn a_quote_walks_the_arrays_the_leg_names_and_no_more() {
    let (mut same, mut both) = (0, 0);
    let one = Walk(1);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for amount in LADDER {
                    let what = format!("{name}: {amount} of {input} on one array");
                    let Ok(wide) =
                        quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    else {
                        continue;
                    };
                    assert_eq!(
                        tick_arrays(&fresh, &pool.reads(&input, one, &fresh.chain())),
                        1,
                        "{what}: `reads` names one tick array"
                    );
                    let mut bench = fresh.clone();
                    match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, one) {
                        Ok(narrow) => {
                            assert_eq!(narrow.amount, wide.amount, "{what}");
                            let mut req = request(
                                &bench,
                                &*pool,
                                &input,
                                amount,
                                narrow.amount,
                                Mode::ExactIn,
                            );
                            req.walk = one;
                            req.walk_steps = narrow.walk_steps;
                            one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
                                .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
                            let ran = swap(&mut bench, &*pool, &req)
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                                .ran()
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            holds(&bench, &case, &*pool, &req, &ran, (amount, narrow.amount))
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            the_fee_is_the_programs(
                                &what,
                                &bench,
                                &*pool,
                                &input,
                                &counted(&fresh, &pool.key()),
                                &narrow,
                                &ran,
                            );
                            assert_eq!(
                                tick_arrays(
                                    &fresh,
                                    &ran.leg
                                        .swap
                                        .accounts
                                        .iter()
                                        .map(|meta| meta.pubkey)
                                        .collect::<Vec<_>>()
                                ),
                                1,
                                "{what}: the leg names one tick array"
                            );
                            assert_eq!(
                                ran.outcome.token_delta(&ran.leg.destination),
                                i128::from(narrow.amount),
                                "{what}"
                            );
                            same += 1;
                        }
                        Err(Refusal::NoDepth) | Err(Refusal::NotHeld(_)) => {
                            let mut req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                            req.walk = one;
                            let sent = swap(&mut bench, &*pool, &req)
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                            let why = sent
                                .outcome
                                .err()
                                .unwrap_or_else(|| panic!("{what}: the program filled it"));
                            assert!(
                                is_the_venues(&why, &MODULE.info().program, PAST_THE_ARRAYS),
                                "{what}: {why}"
                            );
                            println!("{what}: past the array, refused by both ({why})");
                            both += 1;
                        }
                        Err(other) => panic!("{what}: {other}"),
                    }
                }
            }
        }
    }
    println!("{same} on one array as on all, {both} refused by both");
    assert_eq!((same, both), (37, 15), "the same, refused by both");
}

/// **A leg for another wallet pays that wallet**: the trader gives and
/// signs alone, the other wallet's token account receives what the module
/// quoted, and the trader's own account of the output, where it has one,
/// does not move.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let what = format!("{name}: {input} for another wallet");
                assert!(
                    MODULE.info().pays_another_wallet(&pool.pair(), &input),
                    "{what}: the venue pays any token account"
                );
                let amount = 10_000_000;
                let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let mut bench = fresh.clone();
                // The trader has an account of the output too, with
                // something in it: it must not be the one that is paid.
                let out = pool.pair().other(&input).unwrap();
                let trader = bench.trader;
                let own = bench
                    .fund(&trader, &out.mint, &out.token_program, 77)
                    .unwrap();
                let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                req.recipient = ANOTHER;
                req.walk_steps = quoted.walk_steps;
                one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
                    .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                the_fee_is_the_programs(
                    &what,
                    &bench,
                    &*pool,
                    &input,
                    &counted(&fresh, &pool.key()),
                    &quoted,
                    &ran,
                );
                // The other wallet's token account is the bench's own:
                // the one address of the leg no case accounts for.
                let mut missing = unaccounted(&case, &fresh, names(&ran.leg));
                missing.dedup();
                assert_eq!(missing, [ran.leg.destination], "{what}: named");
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
                    "{what}: the trader's own account of the output"
                );
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.source),
                    -i128::from(amount),
                    "{what}: given"
                );
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 9, "swaps for another wallet");
}

/// **A walk past the model's line runs while the program has the compute
/// for it.** `dad-tx` refuses a transaction whose legs it declares, with
/// a fifth more, past what a transaction has. That is the model's
/// refusal: on the dense pool, walks of more turns than it lets through
/// still run at the most compute there is, and pay the quote to the atom,
/// until the program itself runs out.
#[test]
fn a_walk_past_the_line_runs_while_the_program_has_the_compute() {
    let (name, case, fresh) = recorded("raydium-clmm-sol-usdc").remove(0);
    let pool = pools(&case, &fresh).remove(0);
    let pair = pool.pair();
    let mut seen = Vec::new();
    // USDC in, then SOL in: from under the line to past the program.
    for (input, amount) in [
        (pair.quote.mint, 100_000_000_000u64),
        (pair.base.mint, 1_000_000_000_000),
        (pair.quote.mint, 110_000_000_000),
        (pair.quote.mint, 130_000_000_000),
        (pair.quote.mint, 140_000_000_000),
    ] {
        let what = format!("{name}: {amount} of {input}");
        let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let mut bench = fresh.clone();
        let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        req.walk_steps = quoted.walk_steps;
        let asked_more = one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID);
        let sent =
            swap(&mut bench, &*pool, &req).unwrap_or_else(|decline| panic!("{what}: {decline}"));
        // A walk the program runs is refused asked one atom more; the one
        // it has no compute for runs out either way.
        assert_eq!(
            asked_more.is_ok(),
            sent.outcome.is_ok(),
            "{what}: {asked_more:?}"
        );
        let sendable = sent.limit(&*pool, &req).is_ok();
        let turns = quoted.walk_steps.unwrap();
        match &sent.outcome {
            Ok(outcome) => {
                // Sent or not, what the program ran it paid as quoted.
                assert_eq!(
                    outcome.token_delta(&sent.leg.destination),
                    i128::from(quoted.amount),
                    "{what}: received against the quote"
                );
                assert_eq!(outcome.token_delta(&sent.leg.source), -i128::from(amount));
                println!(
                    "{what}: {turns} turns, declared {}, burnt {}",
                    sent.leg.compute_units, outcome.compute_units
                );
                // A walk `dad-tx` lets through is held to all a swap is
                // held to. One it refuses is held to all but the compute,
                // which is what it is past: the trader, the accounts and
                // the lamports are as for any swap.
                let ran = sent.clone().ran().unwrap();
                let amounts = (amount, quoted.amount);
                let held = if sendable {
                    holds(&bench, &case, &*pool, &req, &ran, amounts)
                } else {
                    let over = holds(&bench, &case, &*pool, &req, &ran, amounts).unwrap_err();
                    assert!(
                        over.ends_with("is more than a transaction has"),
                        "{what}: {over}"
                    );
                    moves_what_the_leg_says(&bench, &case, &*pool, &req, &ran, amounts)
                        .and_then(|()| creations_burn_to_the_unit(&bench, &ran))
                };
                held.unwrap_or_else(|why| panic!("{what}: {why}"));
                the_fee_is_the_programs(
                    &what,
                    &bench,
                    &*pool,
                    &input,
                    &counted(&fresh, &pool.key()),
                    &quoted,
                    &ran,
                );
                seen.push((turns, sendable, true));
            }
            Err(why) => {
                assert!(why.contains("exceeded CUs meter"), "{what}: {why}");
                assert!(
                    !sendable,
                    "{what}: sent, and the program ran out of compute"
                );
                println!("{what}: {turns} turns, out of compute");
                seen.push((turns, sendable, false));
            }
        }
    }
    // Turns, whether `dad-tx` lets the transaction through, whether the
    // program ran it.
    assert_eq!(
        seen,
        [
            (102, true, true),
            (107, false, true),
            (113, false, true),
            (138, false, true),
            (151, false, false)
        ]
    );
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program takes, and it
/// pays what the module quotes for that amount. A route writes there what
/// the leg before delivered.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_swapped() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for (built_for, written) in [(10_000_000u64, 3_333_333u64), (1_000_000, 4_000_000)]
                {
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
                        continue;
                    };
                    let mut bench = fresh.clone();
                    let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
                    let ran = with_input(&mut bench, &*pool, &req, written)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    holds(&bench, &case, &*pool, &req, &ran, (written, other.amount))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    the_fee_is_the_programs(
                        &what,
                        &bench,
                        &*pool,
                        &input,
                        &counted(&fresh, &pool.key()),
                        &other,
                        &ran,
                    );
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.source),
                        -i128::from(written),
                        "{what}: given"
                    );
                    assert_eq!(
                        ran.outcome.token_delta(&ran.leg.destination),
                        i128::from(other.amount),
                        "{what}: received against the quote of what was written"
                    );
                    ran_all += 1;
                }
            }
        }
    }
    assert_eq!(ran_all, 18, "legs run with another input");
}

/// **A pool that is not open yet, or whose swaps are disabled, is refused
/// by both.** The states are written: a recorded pool with its opening
/// time moved past the clock, and one with the bit that disables swaps
/// set. The module says the pool does not trade, and the program refuses
/// the leg built from the pool as it was.
#[test]
fn a_pool_that_does_not_trade_is_refused_by_both() {
    use dad_venue_raydium_clmm::accounts::PoolState;
    let mut both = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let input = pool.pair().quote.mint;
            let amount = 10_000_000;
            let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            let later = (fresh.clock().unix_timestamp as u64 + 1_000).to_le_bytes();
            // Whether the pool trades by its bytes: the clock refuses
            // the first, the bytes the second.
            let writes: [(&str, usize, &[u8], u32, bool); 2] = [
                ("not open yet", 1_080, &later, NOT_OPEN_YET, true),
                (
                    "swaps disabled",
                    389,
                    &[PoolState::SWAP_DISABLED],
                    NOT_APPROVED,
                    false,
                ),
            ];
            for (state, at, bytes, code, trades) in writes {
                let what = format!("{name}: {state}");
                let mut bench = fresh.clone();
                let mut account = bench.account(&pool.key()).unwrap();
                account.data[at..at + bytes.len()].copy_from_slice(bytes);
                bench.svm.set_account(pool.key(), account).unwrap();
                let written = MODULE
                    .open(&Candidate::account(pool.key()), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                trades_by_its_bytes(&MODULE, &bench, &*written, trades, &what)
                    .unwrap_or_else(|why| panic!("{why}"));
                match quote(
                    &bench,
                    &*written,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) {
                    Err(Refusal::Inactive(_)) => {}
                    other => panic!("{what}: {other:?}"),
                }
                // The leg of the pool as it was recorded, on the state
                // as it is written.
                let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                let sent = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                let why = sent
                    .outcome
                    .err()
                    .unwrap_or_else(|| panic!("{what}: the program swapped"));
                assert!(
                    is_the_venues(&why, &MODULE.info().program, code),
                    "{what}: {why}"
                );
                println!("{what}: refused by both ({why})");
                both += 1;
            }
        }
    }
    assert_eq!(both, 8, "refused by both");
}

/// The pool's bitmap extension, taken off the bench's chain: a pool whose
/// extension is not on chain, written. Every recorded pool has one.
fn without_extension(bench: &mut Bench, pool: &Address) -> Address {
    let extension = dad_venue_raydium_clmm::program::bitmap_extension(pool).unwrap();
    assert!(
        bench.account(&extension).is_some(),
        "{pool}: the recorded pool has its extension"
    );
    bench
        .svm
        .set_account(extension, Default::default())
        .unwrap();
    assert!(bench.account(&extension).is_none(), "{pool}");
    extension
}

/// Writes the pool's price at `tick`: the tick, and the price of the tick
/// itself.
fn priced_at(bench: &mut Bench, pool: &Address, tick: i32) {
    let mut account = bench.account(pool).unwrap();
    account.data[253..269].copy_from_slice(&sqrt_price_at_tick(tick).unwrap().to_le_bytes());
    account.data[269..273].copy_from_slice(&tick.to_le_bytes());
    bench.svm.set_account(*pool, account).unwrap();
}

/// `leg`, built elsewhere, sent on `bench` as a direct swap, the trader
/// first given what it takes at most.
fn send_built(
    bench: &mut Bench,
    pool: &dyn Pool,
    req: &dad_venue::LegReq,
    leg: &dad_venue::Leg,
) -> Result<Ran, String> {
    let side = pool.pair().side(&req.input).unwrap();
    let trader = bench.trader;
    bench
        .fund(&trader, &side.mint, &side.token_program, req.max_in())
        .unwrap();
    let creations = creations(bench, leg);
    bench.run(leg).map(|outcome| Ran {
        leg: leg.clone(),
        outcome,
        creations,
    })
}

/// **A pool priced past its own bitmap whose bitmap extension is not on
/// chain is refused by both.** The array such a price is in has its bit
/// in the extension, so a pool there has one: the state is written. A
/// recorded pool whose ticks are close enough together for a price past
/// the 1,024 arrays its own bitmap covers is priced there, in the first
/// array past each end and a few arrays further, and its extension is
/// taken off the chain. The module says the pool is degenerate, each way,
/// and builds no leg. The program refuses a swap there with its own error
/// for the extension it is not given (`MissingTickArrayBitmapExtensionAccount`),
/// whether the leg names the extension's address or not: the leg the
/// module built on the pool as it was recorded, and the same leg without
/// that address.
///
/// A price in the last array the pool's own bitmap covers, at each end, is
/// no such pool, and the program runs it. Where the module quotes there,
/// the leg it builds, which names the extension's address after the tick
/// arrays, runs and pays the quote to the atom; elsewhere the module
/// finds no initialized array that way, or one the case did not record,
/// and builds no leg.
#[test]
fn a_pool_priced_past_its_own_bitmap_with_no_extension_is_refused_by_both() {
    /// The ends of the program's scale of ticks.
    const MOST_TICK: i32 = 443_636;
    let mut both = 0;
    let (mut inside_paid, mut inside_no_depth, mut inside_unrecorded) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            let span = state.array_span();
            // The ticks the pool's own bitmap covers: 512 arrays each way.
            let reach = 512 * span;
            if reach + 4 * span > MOST_TICK {
                continue;
            }
            for (tick, past) in [
                (reach, true),
                (reach + 3 * span + 7, true),
                (-reach - 1, true),
                (-reach - 2 * span - 5, true),
                (reach - 1, false),
                (-reach, false),
            ] {
                let mut bench = fresh.clone();
                let extension = without_extension(&mut bench, &key);
                priced_at(&mut bench, &key, tick);
                let written = MODULE
                    .open(&Candidate::account(key), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{name}: at tick {tick}: {refusal}"));
                assert_eq!(
                    PoolState::decode(&bench.account(&key).unwrap().data)
                        .unwrap()
                        .priced_past_its_own_bitmap(),
                    past,
                    "{name}: at tick {tick}"
                );
                for input in mints(&*pool) {
                    let what = format!("{name}: {input} at tick {tick}, no extension");
                    let amount = 10_000_000;
                    let answer = quote(
                        &bench,
                        &*written,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    );
                    if !past {
                        match answer {
                            // Run on the program, the leg as the module
                            // builds it.
                            Ok(quoted) => {
                                let mut req = request(
                                    &bench,
                                    &*written,
                                    &input,
                                    amount,
                                    quoted.amount,
                                    Mode::ExactIn,
                                );
                                req.walk_steps = quoted.walk_steps;
                                let mut after = bench.clone();
                                let ran = swap(&mut after, &*written, &req)
                                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                                    .ran()
                                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                                assert_eq!(
                                    ran.leg.swap.accounts.last().map(|meta| meta.pubkey),
                                    Some(extension),
                                    "{what}: the leg names the extension last"
                                );
                                holds(
                                    &after,
                                    &case,
                                    &*written,
                                    &req,
                                    &ran,
                                    (amount, quoted.amount),
                                )
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                                assert_eq!(
                                    ran.outcome.token_delta(&ran.leg.destination),
                                    i128::from(quoted.amount),
                                    "{what}: received against the quote"
                                );
                                inside_paid += 1;
                            }
                            // No initialized array that way: no leg.
                            Err(Refusal::NoDepth) => {
                                let req =
                                    request(&bench, &*written, &input, amount, 1, Mode::ExactIn);
                                assert!(
                                    written.leg(&req, &bench.chain(), &bench.clock()).is_err(),
                                    "{what}: a leg"
                                );
                                inside_no_depth += 1;
                            }
                            // A tick array the case did not record: the
                            // dense pool's arrays far from its price.
                            Err(Refusal::Absent(array)) => {
                                assert!(!case.accounts.contains_key(&array), "{what}");
                                assert_eq!(
                                    fresh.account(&array).map(|account| account.owner),
                                    None,
                                    "{what}"
                                );
                                inside_unrecorded += 1;
                            }
                            other => panic!("{what}: {other:?}"),
                        }
                        continue;
                    }
                    match answer {
                        Err(Refusal::Degenerate(why)) if why.contains("past its own bitmap") => {}
                        other => panic!("{what}: {other:?}"),
                    }
                    // The leg the module built on the pool as recorded.
                    let recorded_quote =
                        quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                    let req = request(
                        &fresh,
                        &*pool,
                        &input,
                        amount,
                        recorded_quote.amount,
                        Mode::ExactIn,
                    );
                    assert!(
                        written.leg(&req, &bench.chain(), &bench.clock()).is_err(),
                        "{what}: a leg"
                    );
                    let leg = pool
                        .leg(&req, &fresh.chain(), &fresh.clock())
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let mut unnamed = leg.clone();
                    unnamed
                        .swap
                        .accounts
                        .retain(|meta| meta.pubkey != extension);
                    assert_eq!(
                        unnamed.swap.accounts.len() + 1,
                        leg.swap.accounts.len(),
                        "{what}"
                    );
                    for (sent, named) in [(&leg, true), (&unnamed, false)] {
                        let why = send_built(&mut bench.clone(), &*pool, &req, sent)
                            .err()
                            .unwrap_or_else(|| panic!("{what}: the program swapped"));
                        assert!(
                            is_the_venues(&why, &MODULE.info().program, NO_EXTENSION),
                            "{what}: the extension's address named {named}: {why}"
                        );
                        both += 1;
                    }
                }
            }
        }
    }
    println!(
        "{both} swaps refused by both; inside the bitmap {inside_paid} paid, {inside_no_depth} \
         with no depth, {inside_unrecorded} reaching an array the case did not record"
    );
    assert_eq!(both, 32, "swaps refused by both");
    assert_eq!(
        (inside_paid, inside_no_depth, inside_unrecorded),
        (2, 3, 3),
        "in the last arrays the bitmap covers: swaps paid the quote, with no depth, reaching an \
         array the case did not record"
    );
}

/// Lamports sent to `key`, an address with no account: it is then the
/// System program's, with no data, and nobody's program made it.
fn sent_lamports(bench: &mut Bench, key: &Address) {
    assert!(bench.account(key).is_none(), "{key}: an account is there");
    let account = solana_account::Account {
        lamports: 1_000_000_000,
        ..Default::default()
    };
    bench.svm.set_account(*key, account).unwrap();
    let account = bench.account(key).unwrap();
    assert_eq!(
        (account.owner, account.data.len()),
        (SYSTEM_PROGRAM, 0),
        "{key}"
    );
}

/// `leg` with the bitmap extension's address, which it names once, taken
/// out of its swap and, where `at` gives a place, named again at that
/// place among the accounts after the thirteenth.
fn extension_named(leg: &Leg, extension: &Address, at: Option<usize>) -> Leg {
    let mut moved = leg.clone();
    let accounts = &mut moved.swap.accounts;
    let named = accounts.len();
    accounts.retain(|meta| meta.pubkey != *extension);
    assert_eq!(accounts.len() + 1, named, "the extension, named once");
    if let Some(at) = at {
        accounts.insert(13 + at, AccountMeta::new(*extension, false));
    }
    moved
}

/// `leg`, which names the bitmap extension's address last and writable,
/// with that address read-only.
fn extension_read_only(leg: &Leg, extension: &Address) -> Leg {
    let mut read_only = leg.clone();
    let last = read_only.swap.accounts.last_mut().unwrap();
    assert_eq!(
        (last.pubkey, last.is_writable),
        (*extension, true),
        "the extension, named last and writable"
    );
    last.is_writable = false;
    read_only
}

/// The two amounts of a request for `asked` in `mode`, whose quote is
/// `quoted`: what goes in, and what comes out.
fn amounts(mode: Mode, asked: u64, quoted: u64) -> (u64, u64) {
    match mode {
        Mode::ExactIn => (asked, quoted),
        Mode::ExactOut => (quoted, asked),
    }
}

/// The program's own error for a swap past the limit of `mode`.
fn past_the_limit(mode: Mode) -> u32 {
    match mode {
        Mode::ExactIn => TOO_LITTLE_PAID,
        Mode::ExactOut => TOO_MUCH_TAKEN,
    }
}

/// **A pool whose bitmap extension is not on chain, priced inside its own
/// bitmap, pays what the module quoted.** Written: a recorded pool with
/// its extension taken off the chain, and the same with lamports sent to
/// the extension's address, which is then nobody's account. Every recorded
/// pool has its extension, and so have the nine mainnet pools looked at:
/// the state may not be on chain.
///
/// The module quotes each way as it quotes the pool with its extension,
/// and builds one leg whatever the caller holds of the extension: told
/// the address holds none, not holding it, or holding the recorded one,
/// the same instruction, with the extension's address after the tick
/// arrays, writable. The program runs that leg and pays the quote to the
/// atom, with the input pinned and, where the module prices it, with the
/// output pinned; asked one atom more than it pays, or allowed one atom
/// less than it takes, the program refuses it with its own error for the
/// limit.
///
/// Why after the arrays: the program stops reading a swap's accounts at
/// an address that holds none of its accounts. The same leg with the
/// address named first is refused (`NotEnoughTickArrayAccount`): no array
/// is read. Named after the first of several arrays, the swap is the one
/// of a leg that names one array: it runs, and pays the quote, exactly
/// where the module's quote over one array is the whole quote, and is
/// refused with the same error everywhere else. Without the address,
/// and with it last and read-only, the swap runs and pays the same: no
/// swap writes to an address that holds no extension.
#[test]
fn a_pool_with_no_bitmap_extension_on_chain_pays_what_the_module_quoted() {
    let (mut ran_all, mut pinned) = (0, 0);
    let (mut second_ran, mut second_refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for lamports_sent in [false, true] {
                let mut bench = fresh.clone();
                let extension = without_extension(&mut bench, &pool.key());
                if lamports_sent {
                    sent_lamports(&mut bench, &extension);
                }
                let state = if lamports_sent {
                    "lamports at the extension's address"
                } else {
                    "no extension on chain"
                };
                let opened = MODULE
                    .open(&Candidate::account(pool.key()), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{name}: {state}: {refusal}"));
                for input in mints(&*pool) {
                    let amount = an_amount_it_quotes(&fresh, &*pool, &input);
                    let pays = quote(
                        &bench,
                        &*opened,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    )
                    .unwrap_or_else(|refusal| panic!("{name}: {input}, {state}: {refusal}"));
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let what = format!("{name}: {input}, {mode:?}, {state}");
                        let asked = match mode {
                            Mode::ExactIn => amount,
                            Mode::ExactOut => pays.amount,
                        };
                        let quoted =
                            match quote(&bench, &*opened, &input, asked, mode, Walk::WIDEST) {
                                Ok(quoted) => quoted,
                                Err(Refusal::Unsupported(why)) => {
                                    assert!(
                                        mode == Mode::ExactOut && !opened.quotes_exact_out(&input),
                                        "{what}: {why}"
                                    );
                                    continue;
                                }
                                Err(other) => panic!("{what}: {other}"),
                            };
                        assert_eq!(
                            Ok(quoted),
                            quote(&fresh, &*pool, &input, asked, mode, Walk::WIDEST),
                            "{what}: the quote with the extension"
                        );
                        let (amount_in, amount_out) = amounts(mode, asked, quoted.amount);
                        let mut req =
                            request(&bench, &*opened, &input, amount_in, amount_out, mode);
                        req.walk_steps = quoted.walk_steps;
                        // One leg, whatever the caller holds of the
                        // extension: known not to be there, not held, and
                        // held as the pool was recorded with it.
                        let leg = opened
                            .leg(&req, &bench.chain(), &bench.clock())
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                        let not_held = Without(bench.chain(), extension);
                        assert_eq!(
                            opened.quote(&Query {
                                accounts: &not_held,
                                clock: &bench.clock(),
                                input,
                                amount: asked,
                                mode,
                                walk: Walk::WIDEST,
                            }),
                            Ok(quoted),
                            "{what}: the quote of a caller that does not hold the extension"
                        );
                        assert_eq!(
                            opened.leg(&req, &not_held, &bench.clock()).as_ref(),
                            Ok(&leg),
                            "{what}: the leg of a caller that does not hold the extension"
                        );
                        assert_eq!(
                            pool.leg(&req, &fresh.chain(), &fresh.clock()).as_ref(),
                            Ok(&leg),
                            "{what}: the leg of a caller that holds the extension"
                        );
                        let named = &leg.swap.accounts[13..];
                        assert_eq!(
                            named.last().map(|meta| (
                                meta.pubkey,
                                meta.is_signer,
                                meta.is_writable
                            )),
                            Some((extension, false, true)),
                            "{what}: the leg names the extension last, writable"
                        );
                        let arrays = named.len() - 1;

                        // Named first: no array is read.
                        let first = extension_named(&leg, &extension, Some(0));
                        let why = send_built(&mut bench.clone(), &*opened, &req, &first)
                            .err()
                            .unwrap_or_else(|| panic!("{what}: named first, the program swapped"));
                        assert!(
                            is_the_venues(&why, &MODULE.info().program, PAST_THE_ARRAYS),
                            "{what}: named first: {why}"
                        );
                        // Named after the first of several arrays: the
                        // swap of a leg that names one array.
                        if arrays > 1 {
                            let second = extension_named(&leg, &extension, Some(1));
                            let over_one = quote(&bench, &*opened, &input, asked, mode, Walk(1));
                            match send_built(&mut bench.clone(), &*opened, &req, &second) {
                                Ok(ran) => {
                                    assert_eq!(over_one, Ok(quoted), "{what}: named second, ran");
                                    assert_eq!(
                                        (
                                            -ran.outcome.token_delta(&leg.source),
                                            ran.outcome.token_delta(&leg.destination)
                                        ),
                                        (i128::from(amount_in), i128::from(amount_out)),
                                        "{what}: named second"
                                    );
                                    second_ran += 1;
                                }
                                Err(why) => {
                                    assert!(
                                        is_the_venues(
                                            &why,
                                            &MODULE.info().program,
                                            PAST_THE_ARRAYS
                                        ),
                                        "{what}: named second: {why}"
                                    );
                                    assert_ne!(over_one, Ok(quoted), "{what}: named second");
                                    second_refused += 1;
                                }
                            }
                        }
                        // Not named, and named last read-only: the swap of
                        // the leg that names it last, writable.
                        let unnamed = extension_named(&leg, &extension, None);
                        let read_only = extension_read_only(&leg, &extension);
                        for (variant, sent) in [("not named", &unnamed), ("read-only", &read_only)]
                        {
                            let outcome = send_built(&mut bench.clone(), &*opened, &req, sent)
                                .unwrap_or_else(|why| panic!("{what}: {variant}: {why}"))
                                .outcome;
                            assert_eq!(
                                (
                                    -outcome.token_delta(&leg.source),
                                    outcome.token_delta(&leg.destination)
                                ),
                                (i128::from(amount_in), i128::from(amount_out)),
                                "{what}: {variant}"
                            );
                        }

                        // The module's own leg.
                        one_atom_short(&bench, &*opened, &req, past_the_limit(mode))
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let mut after = bench.clone();
                        let ran = swap(&mut after, &*opened, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: the module's leg: {why}"));
                        assert_eq!(ran.leg, leg, "{what}");
                        holds(&after, &case, &*opened, &req, &ran, (amount_in, amount_out))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(
                            (
                                -ran.outcome.token_delta(&ran.leg.source),
                                ran.outcome.token_delta(&ran.leg.destination)
                            ),
                            (i128::from(amount_in), i128::from(amount_out)),
                            "{what}: given and received against the quote"
                        );
                        ran_all += 1;
                        pinned += u32::from(mode == Mode::ExactOut);
                    }
                }
            }
        }
    }
    println!(
        "{ran_all} swaps on a pool with no extension, {pinned} of them with the output pinned; \
         with the address after the first of several arrays {second_ran} ran and \
         {second_refused} were refused"
    );
    assert_eq!(
        (ran_all, pinned),
        (34, 14),
        "swaps on a pool with no extension on chain, with the output pinned"
    );
    assert_eq!(
        (second_ran, second_refused),
        (12, 8),
        "with the address after the first of several arrays: ran, refused"
    );
}

/// **The bitmap extension is read from where the leg names it, after the
/// tick arrays, by a swap that needs it.** The program takes its own
/// account at the extension's address as the extension wherever a swap
/// names it. Two swaps cannot do without it, and each is run with the
/// module's leg and with the same leg less that address.
///
/// From the start: a pool priced past the 1,024 arrays its own bitmap
/// covers, written, on the pools whose ticks are close enough together,
/// with the extension the pool was recorded with. The array such a price
/// is in has its bit in the extension, and the program asks it before it
/// reads a tick. Where the module quotes, its leg runs and pays the quote
/// to the atom, in each mode it prices, and the same with the address
/// read-only, these swaps emptying no array; without the address the
/// program refuses the swap (`MissingTickArrayBitmapExtensionAccount`).
///
/// On the way: a swap of more than the arrays of the pool's own bitmap
/// fill, on the pools as recorded. The module has no quote (`no_depth`).
/// The program goes on to the extension for the next array: given it, it
/// finds none and refuses the swap for its depth
/// (`LiquidityInsufficient`); not given it, it refuses for the extension.
/// With the extension taken off the chain the module still has no quote
/// and the program refuses its leg for the extension. Where the pool's
/// own bitmap covers the whole scale of ticks the program never asks:
/// with the address and without it the answer is the same. On the dense
/// pool the swap runs out of compute before its arrays end, which is no
/// refusal, and is counted apart.
#[test]
fn a_swap_that_needs_the_bitmap_extension_finds_it_after_the_arrays() {
    /// The end of the program's scale of ticks.
    const MOST_TICK: i32 = 443_636;
    let program = MODULE.info().program;
    let (mut paid, mut pinned, mut no_depth, mut unrecorded) = (0, 0, 0, 0);
    let (mut looked, mut never_asked, mut out_of_compute) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let extension = dad_venue_raydium_clmm::program::bitmap_extension(&key).unwrap();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            let span = state.array_span();
            // The ticks the pool's own bitmap covers: 512 arrays each way.
            let reach = 512 * span;

            // On the way.
            for input in mints(&*pool) {
                let what = format!("{name}: {input}, past the pool's own arrays");
                let amount = LADDER[LADDER.len() - 1];
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Err(Refusal::NoDepth) => {}
                    // The pool fills it.
                    Ok(_) => continue,
                    Err(other) => panic!("{what}: {other}"),
                }
                let req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
                let leg = pool
                    .leg(&req, &fresh.chain(), &fresh.clock())
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                assert_eq!(
                    leg.swap.accounts.last().map(|meta| meta.pubkey),
                    Some(extension),
                    "{what}: the leg names the extension last"
                );
                let unnamed = extension_named(&leg, &extension, None);
                let refused = |bench: &Bench, leg: &Leg| {
                    send_built(&mut bench.clone(), &*pool, &req, leg)
                        .err()
                        .unwrap_or_else(|| panic!("{what}: the program swapped"))
                };
                let (with, without) = (refused(&fresh, &leg), refused(&fresh, &unnamed));
                if !is_an_error_of(&with, &program) {
                    assert!(
                        with.contains("ProgramFailedToComplete")
                            && without.contains("ProgramFailedToComplete"),
                        "{what}: {with} / {without}"
                    );
                    out_of_compute += 1;
                    continue;
                }
                assert!(
                    is_the_venues(&with, &program, CANNOT_FILL),
                    "{what}: {with}"
                );
                if reach > MOST_TICK {
                    assert!(
                        is_the_venues(&without, &program, CANNOT_FILL),
                        "{what}: without the address: {without}"
                    );
                    never_asked += 1;
                    continue;
                }
                assert!(
                    is_the_venues(&without, &program, NO_EXTENSION),
                    "{what}: without the address: {without}"
                );
                // The same pool with no extension on chain: no quote, and
                // the leg, which names the address, is refused for it.
                let mut bare = fresh.clone();
                without_extension(&mut bare, &key);
                let opened = MODULE
                    .open(&Candidate::account(key), &bare.chain())
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                assert_eq!(
                    quote(&bare, &*opened, &input, amount, Mode::ExactIn, Walk::WIDEST),
                    Err(Refusal::NoDepth),
                    "{what}: no extension on chain"
                );
                assert_eq!(
                    opened.leg(&req, &bare.chain(), &bare.clock()).as_ref(),
                    Ok(&leg),
                    "{what}: no extension on chain"
                );
                let why = refused(&bare, &leg);
                assert!(
                    is_the_venues(&why, &program, NO_EXTENSION),
                    "{what}: no extension on chain: {why}"
                );
                looked += 1;
            }

            // From the start.
            if reach + 4 * span > MOST_TICK {
                continue;
            }
            for tick in [
                reach,
                reach + 3 * span + 7,
                -reach - 1,
                -reach - 2 * span - 5,
            ] {
                let mut bench = fresh.clone();
                priced_at(&mut bench, &key, tick);
                assert!(
                    PoolState::decode(&bench.account(&key).unwrap().data)
                        .unwrap()
                        .priced_past_its_own_bitmap(),
                    "{name}: at tick {tick}"
                );
                let written = MODULE
                    .open(&Candidate::account(key), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{name}: at tick {tick}: {refusal}"));
                for input in mints(&*pool) {
                    let amount = 10_000_000;
                    let pays = match quote(
                        &bench,
                        &*written,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    ) {
                        Ok(pays) => pays,
                        // No initialized array that way: no leg.
                        Err(Refusal::NoDepth) => {
                            let req = request(&bench, &*written, &input, amount, 1, Mode::ExactIn);
                            assert!(
                                written.leg(&req, &bench.chain(), &bench.clock()).is_err(),
                                "{name}: {input} at tick {tick}: a leg"
                            );
                            no_depth += 1;
                            continue;
                        }
                        // A tick array the case did not record.
                        Err(Refusal::Absent(array)) => {
                            assert!(
                                unaccounted(&case, &fresh, [array]) == [array],
                                "{name}: {input} at tick {tick}"
                            );
                            unrecorded += 1;
                            continue;
                        }
                        Err(other) => panic!("{name}: {input} at tick {tick}: {other}"),
                    };
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let what = format!("{name}: {input} at tick {tick}, {mode:?}");
                        let asked = match mode {
                            Mode::ExactIn => amount,
                            Mode::ExactOut => pays.amount,
                        };
                        let quoted =
                            match quote(&bench, &*written, &input, asked, mode, Walk::WIDEST) {
                                Ok(quoted) => quoted,
                                Err(Refusal::Unsupported(why)) => {
                                    assert!(
                                        mode == Mode::ExactOut && !written.quotes_exact_out(&input),
                                        "{what}: {why}"
                                    );
                                    continue;
                                }
                                Err(other) => panic!("{what}: {other}"),
                            };
                        let (amount_in, amount_out) = amounts(mode, asked, quoted.amount);
                        let mut req =
                            request(&bench, &*written, &input, amount_in, amount_out, mode);
                        req.walk_steps = quoted.walk_steps;
                        one_atom_short(&bench, &*written, &req, past_the_limit(mode))
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let mut after = bench.clone();
                        let ran = swap(&mut after, &*written, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: the module's leg: {why}"));
                        assert_eq!(
                            ran.leg
                                .swap
                                .accounts
                                .last()
                                .map(|meta| (meta.pubkey, meta.is_writable)),
                            Some((extension, true)),
                            "{what}: the leg names the extension last, writable"
                        );
                        holds(
                            &after,
                            &case,
                            &*written,
                            &req,
                            &ran,
                            (amount_in, amount_out),
                        )
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(
                            (
                                -ran.outcome.token_delta(&ran.leg.source),
                                ran.outcome.token_delta(&ran.leg.destination)
                            ),
                            (i128::from(amount_in), i128::from(amount_out)),
                            "{what}: given and received against the quote"
                        );
                        // Read-only, it is the same swap: it writes
                        // nothing to the extension.
                        let read_only = extension_read_only(&ran.leg, &extension);
                        let outcome = send_built(&mut bench.clone(), &*written, &req, &read_only)
                            .unwrap_or_else(|why| panic!("{what}: read-only: {why}"))
                            .outcome;
                        assert_eq!(
                            (
                                -outcome.token_delta(&ran.leg.source),
                                outcome.token_delta(&ran.leg.destination)
                            ),
                            (i128::from(amount_in), i128::from(amount_out)),
                            "{what}: read-only"
                        );
                        assert_eq!(
                            after.account(&extension),
                            bench.account(&extension),
                            "{what}: the extension after the swap"
                        );
                        // Without the address the program has no
                        // extension to ask.
                        let unnamed = extension_named(&ran.leg, &extension, None);
                        let why = send_built(&mut bench.clone(), &*written, &req, &unnamed)
                            .err()
                            .unwrap_or_else(|| panic!("{what}: not named, the program swapped"));
                        assert!(
                            is_the_venues(&why, &program, NO_EXTENSION),
                            "{what}: not named: {why}"
                        );
                        paid += 1;
                        pinned += u32::from(mode == Mode::ExactOut);
                    }
                }
            }
        }
    }
    println!(
        "priced past its own bitmap: {paid} swaps paid the quote ({pinned} with the output \
         pinned), {no_depth} with no depth, {unrecorded} reaching an array the case did not \
         record; past the pool's own arrays: {looked} looked in the extension, {never_asked} \
         never asked, {out_of_compute} out of compute"
    );
    assert_eq!(
        (paid, pinned, no_depth, unrecorded),
        (8, 4, 4, 8),
        "priced past its own bitmap: paid, of them pinned, with no depth, an array not recorded"
    );
    assert_eq!(
        (looked, never_asked, out_of_compute),
        (2, 3, 2),
        "past the pool's own arrays: looked in the extension, never asked, out of compute"
    );
}

/// **An account as long as an extension under another owner, at the
/// extension's address, is refused by both.** The address is derived
/// from the program's own seeds, so nobody but the program can put an
/// account there: the state is written, and the chain does not have it.
/// The program takes an account of an extension's length at that
/// address for the extension, whatever its bytes, and refuses it for its
/// owner with its framework's error (`AccountOwnedByWrongProgram`),
/// named last, as the module names it, or first. The module has no quote
/// and no leg, each way: the recorded extension's bytes and as many
/// zeros, under another program and under the System program.
///
/// Of any other length the account is no extension to the program, as
/// lamports there are none: a byte, a byte short of the length and a
/// byte over it. The module quotes as it quotes the pool without an
/// extension, and the program runs its leg and pays the quote.
#[test]
fn an_account_as_long_as_an_extension_under_another_owner_is_refused_by_both() {
    /// `AccountOwnedByWrongProgram`, of the framework the program is
    /// written in.
    const ANOTHER_OWNER: u32 = 3_007;
    let program = MODULE.info().program;
    let (mut refused, mut paid) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let extension = dad_venue_raydium_clmm::program::bitmap_extension(&key).unwrap();
            let recorded = fresh.account(&extension).unwrap();
            let len = recorded.data.len();
            for (owner, data) in [
                (ANOTHER, recorded.data.clone()),
                (ANOTHER, vec![0u8; len]),
                (SYSTEM_PROGRAM, recorded.data.clone()),
                (SYSTEM_PROGRAM, vec![0u8; len]),
                (ANOTHER, vec![0u8; 1]),
                (ANOTHER, vec![0u8; len - 1]),
                (ANOTHER, vec![0u8; len + 1]),
                (SYSTEM_PROGRAM, vec![0u8; len - 1]),
            ] {
                let as_long = data.len() == len;
                let what = format!(
                    "{name}: {} bytes of {owner} at the extension's address",
                    data.len()
                );
                let mut bench = fresh.clone();
                let others = solana_account::Account {
                    owner,
                    data,
                    ..recorded.clone()
                };
                bench.svm.set_account(extension, others).unwrap();
                let written = MODULE
                    .open(&Candidate::account(key), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                for input in mints(&*pool) {
                    let what = format!("{what}: {input}");
                    let amount = an_amount_it_quotes(&fresh, &*pool, &input);
                    let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                    let req = request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                    let answer = quote(
                        &bench,
                        &*written,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    );
                    if !as_long {
                        assert_eq!(answer, Ok(quoted), "{what}");
                        let mut after = bench.clone();
                        let ran = swap(&mut after, &*written, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: the module's leg: {why}"));
                        holds(
                            &after,
                            &case,
                            &*written,
                            &req,
                            &ran,
                            (amount, quoted.amount),
                        )
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                        assert_eq!(
                            ran.outcome.token_delta(&ran.leg.destination),
                            i128::from(quoted.amount),
                            "{what}: received against the quote"
                        );
                        paid += 1;
                        continue;
                    }
                    match answer {
                        Err(Refusal::Degenerate(why)) if why.contains("another owner's") => {}
                        other => panic!("{what}: {other:?}"),
                    }
                    assert!(
                        written.leg(&req, &bench.chain(), &bench.clock()).is_err(),
                        "{what}: a leg"
                    );
                    let leg = pool
                        .leg(&req, &fresh.chain(), &fresh.clock())
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let first = extension_named(&leg, &extension, Some(0));
                    for (sent, place) in [(&leg, "last"), (&first, "first")] {
                        let why = send_built(&mut bench.clone(), &*pool, &req, sent)
                            .err()
                            .unwrap_or_else(|| {
                                panic!("{what}: named {place}, the program swapped")
                            });
                        assert!(
                            is_the_venues(&why, &program, ANOTHER_OWNER),
                            "{what}: named {place}: {why}"
                        );
                        refused += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        (refused, paid),
        (80, 40),
        "swaps refused by both, and paid on an account of another length"
    );
}

/// Where the bit of tick array `index` is in a pool's account or in its
/// bitmap extension, as the program lays them out: the pool's own bitmap
/// from byte 904, 1,024 bits from array −512 up; the extension's from
/// byte 40, fourteen groups of 512 bits for the arrays from 512 up, then
/// fourteen for the arrays from −513 down, each group written from its
/// far end.
fn bit_of_array(index: i32) -> (bool, usize, u32) {
    if (-512..512).contains(&index) {
        let bit = (index + 512) as usize;
        return (true, 904 + (bit / 64) * 8, (bit % 64) as u32);
    }
    let (base, offset) = if index >= 512 {
        (40, (index - 512) as usize)
    } else {
        (40 + 14 * 64, (-index - 513) as usize)
    };
    let (group, in_group) = (offset / 512, offset % 512);
    let bit = if index >= 512 {
        in_group
    } else {
        511 - in_group
    };
    (false, base + group * 64 + (bit / 64) * 8, (bit % 64) as u32)
}

/// **A pool at the edge of its own bitmap, with arrays past it.**
/// Written over a recorded pool whose ticks are close enough together:
/// its own bitmap and its extension emptied; its liquidity `liquidity`;
/// its price ten ticks into the last array its own bitmap covers, upward
/// (array 511) or downward (−512); one initialized tick ahead in that
/// array; and two arrays past it that only the extension names, one
/// array apart (512 and 514, or −513 and −515), with two initialized
/// ticks and one. No tick moves the liquidity. The arrays are a recorded
/// array of the pool with its ticks written; their addresses are in the
/// swap's order.
fn at_the_edge_of_its_bitmap(
    case: &Case,
    fresh: &Bench,
    pool: &Address,
    up: bool,
    liquidity: u128,
) -> (Bench, Vec<Address>) {
    at_the_edge_and_on_to(
        case,
        fresh,
        pool,
        up,
        liquidity,
        if up { 514 } else { -515 },
    )
}

/// [`at_the_edge_of_its_bitmap`], its third array at `third`: one the
/// extension names, further on the swap's way.
fn at_the_edge_and_on_to(
    case: &Case,
    fresh: &Bench,
    pool: &Address,
    up: bool,
    liquidity: u128,
    third: i32,
) -> (Bench, Vec<Address>) {
    let program = MODULE.info().program;
    let state = PoolState::decode(&fresh.account(pool).unwrap().data).unwrap();
    let spacing = i32::from(state.tick_spacing);
    let span = state.array_span();
    let extension = dad_venue_raydium_clmm::program::bitmap_extension(pool).unwrap();
    let mut bench = fresh.clone();
    // A recorded tick array of the pool: its header, and its lamports.
    let template = case
        .accounts
        .iter()
        .find(|(_, account)| {
            account.owner == program
                && account.data.len() > 10_124
                && account.data[8..40] == pool.to_bytes()
                && TickArray::decode(&account.data).is_some()
        })
        .map(|(key, _)| fresh.account(key).unwrap())
        .expect("a tick array of the pool");
    let mut account = bench.account(pool).unwrap();
    account.data[904..904 + 128].fill(0);
    account.data[237..253].copy_from_slice(&liquidity.to_le_bytes());
    bench.svm.set_account(*pool, account).unwrap();
    let mut emptied = bench.account(&extension).unwrap();
    emptied.data[40..].fill(0);
    bench.svm.set_account(extension, emptied).unwrap();
    // (array, the ticks initialized in it, as places from its first)
    let (edge, arrays): (i32, [(i32, &[i32]); 3]) = if up {
        (511, [(511, &[30]), (512, &[5, 40]), (third, &[20])])
    } else {
        (-512, [(-512, &[20]), (-513, &[50, 10]), (third, &[30])])
    };
    priced_at(
        &mut bench,
        pool,
        edge * span + if up { 10 } else { 45 } * spacing,
    );
    let mut keys = Vec::new();
    for (index, places) in arrays {
        let start = index * span;
        let mut array = template.clone();
        array.data[40..].fill(0);
        array.data[40..44].copy_from_slice(&start.to_le_bytes());
        for place in places {
            // A tick: its index, no liquidity to add or take, and one
            // unit of liquidity that refers to it.
            let at = 44 + *place as usize * 168;
            let tick = start + place * spacing;
            array.data[at..at + 4].copy_from_slice(&tick.to_le_bytes());
            array.data[at + 20..at + 36].copy_from_slice(&1u128.to_le_bytes());
        }
        array.data[10_124] = places.len() as u8;
        let key = dad_venue_raydium_clmm::program::tick_array(pool, start).unwrap();
        bench.svm.set_account(key, array).unwrap();
        keys.push(key);
        let (own, at, bit) = bit_of_array(index);
        let holder = if own { *pool } else { extension };
        let mut account = bench.account(&holder).unwrap();
        let mut word = u64::from_le_bytes(account.data[at..at + 8].try_into().unwrap());
        word |= 1 << bit;
        account.data[at..at + 8].copy_from_slice(&word.to_le_bytes());
        bench.svm.set_account(holder, account).unwrap();
    }
    (bench, keys)
}

/// **A swap walks from the arrays of the pool's own bitmap on into the
/// arrays the extension names.** No recorded pool is priced near the end
/// of its own bitmap with its next arrays recorded: the state is written
/// ([`at_the_edge_of_its_bitmap`]), on the two pools whose ticks are
/// close enough together, upward and downward, at two liquidities.
///
/// Over a ladder of amounts, with the input pinned and with the output
/// pinned: the module's leg names the three arrays in the swap's order
/// and the extension after them, all writable; the program runs it and
/// pays the quote to the atom, and refuses it one atom short. Which
/// arrays a swap needs is the module's to say, by its quote over one
/// array and over two: a swap that ends in the pool's own array runs
/// without the extension's address and pays the same; one that needs an
/// array of the extension's is refused without it
/// (`MissingTickArrayBitmapExtensionAccount`).
///
/// These swaps cross ticks of liquidity, the last initialized tick of an
/// array among them, and a tick of liquidity that is crossed stays
/// initialized: every array counts the ticks it counted, the extension
/// is as it was to the byte, and with the address read-only the swap is
/// the same swap.
///
/// Past the last array the module has no quote (`no_depth`), and the
/// program refuses its leg for the pool's depth
/// (`LiquidityInsufficient`): it read the extension to its end.
#[test]
fn a_swap_walks_from_the_pools_own_arrays_into_the_extensions() {
    /// The end of the program's scale of ticks.
    const MOST_TICK: i32 = 443_636;
    let program = MODULE.info().program;
    let (mut in_own, mut into_first, mut into_second, mut no_depth) = (0, 0, 0, 0);
    let mut pinned = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let span = PoolState::decode(&fresh.account(&key).unwrap().data)
                .unwrap()
                .array_span();
            if 516 * span > MOST_TICK {
                continue;
            }
            let extension = dad_venue_raydium_clmm::program::bitmap_extension(&key).unwrap();
            for (up, liquidity) in [
                (true, 1_000_000_000u128),
                (true, 50_000_000_000),
                (false, 1_000_000_000),
                (false, 50_000_000_000),
            ] {
                let (bench, arrays) = at_the_edge_of_its_bitmap(&case, &fresh, &key, up, liquidity);
                let opened = MODULE
                    .open(&Candidate::account(key), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
                let pair = opened.pair();
                // Upward the price rises: token 1 goes in.
                let input = if up { pair.quote.mint } else { pair.base.mint };
                let mut amount = 1_000u64;
                while amount < 4_000_000_000_000_000 {
                    amount = amount * 3 / 2 + 7;
                    let what = format!("{name}: up {up}, liquidity {liquidity}, {amount}");
                    let pays = match quote(
                        &bench,
                        &*opened,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    ) {
                        Ok(pays) => pays,
                        Err(Refusal::NoDepth) => {
                            let req = request(&bench, &*opened, &input, amount, 1, Mode::ExactIn);
                            let leg = opened
                                .leg(&req, &bench.chain(), &bench.clock())
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                            let why = send_built(&mut bench.clone(), &*opened, &req, &leg)
                                .err()
                                .unwrap_or_else(|| panic!("{what}: the program swapped"));
                            assert!(is_the_venues(&why, &program, CANNOT_FILL), "{what}: {why}");
                            no_depth += 1;
                            continue;
                        }
                        Err(other) => panic!("{what}: {other}"),
                    };
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let what = format!("{what}, {mode:?}");
                        let asked = match mode {
                            Mode::ExactIn => amount,
                            Mode::ExactOut => pays.amount,
                        };
                        let quoted =
                            match quote(&bench, &*opened, &input, asked, mode, Walk::WIDEST) {
                                Ok(quoted) => quoted,
                                Err(Refusal::Unsupported(why)) => {
                                    assert!(
                                        mode == Mode::ExactOut && !opened.quotes_exact_out(&input),
                                        "{what}: {why}"
                                    );
                                    continue;
                                }
                                Err(other) => panic!("{what}: {other}"),
                            };
                        let (amount_in, amount_out) = amounts(mode, asked, quoted.amount);
                        let mut req =
                            request(&bench, &*opened, &input, amount_in, amount_out, mode);
                        req.walk_steps = quoted.walk_steps;
                        one_atom_short(&bench, &*opened, &req, past_the_limit(mode))
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let mut after = bench.clone();
                        let ran = swap(&mut after, &*opened, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: the module's leg: {why}"));
                        // The arrays in the swap's order, then the
                        // extension, all writable.
                        let named: Vec<(Address, bool)> = ran.leg.swap.accounts[13..]
                            .iter()
                            .map(|meta| (meta.pubkey, meta.is_writable))
                            .collect();
                        let expected: Vec<(Address, bool)> = arrays
                            .iter()
                            .map(|array| (*array, true))
                            .chain([(extension, true)])
                            .collect();
                        assert_eq!(named, expected, "{what}: the accounts after the thirteenth");
                        holds(&after, &case, &*opened, &req, &ran, (amount_in, amount_out))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let moved = |outcome: &dad_conformance::Outcome| {
                            (
                                -outcome.token_delta(&ran.leg.source),
                                outcome.token_delta(&ran.leg.destination),
                            )
                        };
                        let quote_paid = (i128::from(amount_in), i128::from(amount_out));
                        assert_eq!(moved(&ran.outcome), quote_paid, "{what}: against the quote");
                        // The arrays the swap needs, by the module's
                        // quotes over one array and over two.
                        let over = |walk: u8| {
                            quote(&bench, &*opened, &input, asked, mode, Walk(walk)) == Ok(quoted)
                        };
                        let needs = if over(1) {
                            1
                        } else if over(2) {
                            2
                        } else {
                            3
                        };
                        let unnamed = extension_named(&ran.leg, &extension, None);
                        let without = send_built(&mut bench.clone(), &*opened, &req, &unnamed);
                        if needs == 1 {
                            let outcome = without
                                .unwrap_or_else(|why| panic!("{what}: not named: {why}"))
                                .outcome;
                            assert_eq!(moved(&outcome), quote_paid, "{what}: not named");
                            in_own += 1;
                        } else {
                            let why = without.err().unwrap_or_else(|| {
                                panic!("{what}: not named, the program swapped")
                            });
                            assert!(
                                is_the_venues(&why, &program, NO_EXTENSION),
                                "{what}: not named: {why}"
                            );
                            into_first += u32::from(needs == 2);
                            into_second += u32::from(needs == 3);
                        }
                        // A tick of liquidity that is crossed stays
                        // initialized: the arrays count what they
                        // counted, and the extension is as it was.
                        for array in &arrays {
                            assert_eq!(
                                after.account(array).unwrap().data[INITIALIZED_TICKS_AT],
                                bench.account(array).unwrap().data[INITIALIZED_TICKS_AT],
                                "{what}: the initialized ticks of {array}"
                            );
                        }
                        assert_eq!(
                            after.account(&extension),
                            bench.account(&extension),
                            "{what}: the extension after the swap"
                        );
                        // Read-only, it is the same swap.
                        let read_only = extension_read_only(&ran.leg, &extension);
                        let outcome = send_built(&mut bench.clone(), &*opened, &req, &read_only)
                            .unwrap_or_else(|why| panic!("{what}: read-only: {why}"))
                            .outcome;
                        assert_eq!(moved(&outcome), quote_paid, "{what}: read-only");
                        pinned += u32::from(mode == Mode::ExactOut);
                    }
                }
            }
        }
    }
    println!(
        "{in_own} swaps ended in the pool's own array, {into_first} needed the extension's \
         first array and {into_second} its second, {pinned} of them all with the output pinned; \
         {no_depth} past the last array"
    );
    assert_eq!(
        (in_own, into_first, into_second, pinned, no_depth),
        (404, 60, 28, 246, 330),
        "swaps that ended in the pool's own array, that needed the extension's first array, its \
         second, of them all with the output pinned, and past the last array"
    );
}

/// Where a tick array keeps its ticks, how long a tick is, and where the
/// array counts the ticks that are initialized. A tick holds its limit
/// orders at 124 (placed, none of them filled) and at 132 (what is left
/// of the ones partly filled), and the liquidity that refers to it at 20.
const TICKS_AT: usize = 44;
const TICK_LEN: usize = 168;
const INITIALIZED_TICKS_AT: usize = 10_124;

/// The limit orders left to fill on the tick at `place` of the tick array
/// at `key`.
fn orders_at(bench: &Bench, key: &Address, place: usize) -> u64 {
    let data = bench.account(key).unwrap().data;
    let at = TICKS_AT + place * TICK_LEN;
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    word(at + 124) + word(at + 132)
}

/// **A recorded tick that holds limit orders and no liquidity**: its 168
/// bytes as the chain held them, the first such tick of the tick arrays
/// of the case `name`, in the order of their addresses.
fn a_recorded_tick_of_orders(name: &str) -> Vec<u8> {
    let program = MODULE.info().program;
    let (_, case, fresh) = recorded(name).remove(0);
    for (key, account) in &case.accounts {
        if account.owner != program || TickArray::decode(&account.data).is_none() {
            continue;
        }
        let data = fresh.account(key).unwrap().data;
        for place in 0..60 {
            let tick = &data[TICKS_AT + place * TICK_LEN..][..TICK_LEN];
            let word = |at: usize| u64::from_le_bytes(tick[at..at + 8].try_into().unwrap());
            let liquidity = u128::from_le_bytes(tick[20..36].try_into().unwrap());
            if word(124) + word(132) > 0 && liquidity == 0 {
                return tick.to_vec();
            }
        }
    }
    panic!("{name}: no recorded tick with orders and no liquidity");
}

/// **A swap that empties a tick array of the extension's writes the
/// extension.** A tick array counts its initialized ticks, and the bitmap
/// that names the array holds its bit while it has one. A tick with limit
/// orders and no liquidity is initialized by its orders alone: the swap
/// that takes them whole leaves it uninitialized, and where it was the
/// array's only one the program clears the array's bit. For an array past
/// the 1,024 the pool's own bitmap covers, that bit is in the extension.
///
/// Written: the pool at the edge of its own bitmap
/// ([`at_the_edge_of_its_bitmap`]), with one of its arrays holding a
/// single initialized tick, a recorded tick of orders with no liquidity
/// put at the twenty-sixth place of the array: the first array the
/// extension names (512 upward, −513 downward), or, beside it, the last
/// array of the pool's own bitmap (511, −512), whose bit is in the pool's
/// account.
///
/// By the module's own quotes: the largest input the pool takes and four
/// just under it, which take the orders whole and go on past them, and
/// four parts of it, which leave some of the orders; with the input
/// pinned and with the output pinned where the module prices it. Each
/// swap is run with the module's leg, which names the extension last and
/// writable, pays the quote to the atom, is refused one atom short and
/// passes every point a swap is held to. Then, by what the program left:
///
/// - the orders taken whole, in an array of the extension's: the array
///   counts no initialized tick, and the extension differs from what it
///   was in one bit, the array's (byte 40 from 0x05 to 0x04 upward, byte
///   999 from 0xa0 to 0x20 downward). The same leg with the address
///   read-only is refused (`AccountNotMutable`);
/// - the orders taken whole, in the pool's own array: the array counts
///   none, the pool's own bitmap lost a bit, the extension is as it was,
///   and the read-only leg runs and pays the same;
/// - orders left, in either: the array counts its tick, both bitmaps are
///   as they were, and the read-only leg runs and pays the same.
#[test]
fn a_swap_that_empties_an_array_of_the_extensions_writes_the_extension() {
    /// `AccountNotMutable`, of the framework the program is written in.
    const NOT_MUTABLE: u32 = 3_006;
    /// The end of the program's scale of ticks.
    const MOST_TICK: i32 = 443_636;
    /// The place of the tick of orders in its array.
    const PLACE: usize = 25;
    let program = MODULE.info().program;
    let orders_tick = a_recorded_tick_of_orders("raydium-clmm-token-2022");
    // (in an array of the extension's, upward) -> swaps that took the
    // orders whole, of them with the output pinned, swaps that left some.
    let mut seen = std::collections::BTreeMap::<(bool, bool), (u32, u32, u32)>::new();
    let mut written_bits = std::collections::BTreeSet::new();
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            if 516 * state.array_span() > MOST_TICK {
                continue;
            }
            let spacing = i32::from(state.tick_spacing);
            let extension = dad_venue_raydium_clmm::program::bitmap_extension(&key).unwrap();
            for (up, of_the_extensions) in
                [(true, true), (false, true), (true, false), (false, false)]
            {
                let (mut bench, arrays) =
                    at_the_edge_of_its_bitmap(&case, &fresh, &key, up, 1_000_000_000);
                // The array: one initialized tick, of orders.
                let (emptied, index) = match (of_the_extensions, up) {
                    (true, true) => (arrays[1], 512),
                    (true, false) => (arrays[1], -513),
                    (false, true) => (arrays[0], 511),
                    (false, false) => (arrays[0], -512),
                };
                let mut account = bench.account(&emptied).unwrap();
                let start = i32::from_le_bytes(account.data[40..44].try_into().unwrap());
                assert_eq!(start, index * state.array_span(), "{name}");
                account.data[TICKS_AT..INITIALIZED_TICKS_AT].fill(0);
                let mut tick = orders_tick.clone();
                tick[..4].copy_from_slice(&(start + PLACE as i32 * spacing).to_le_bytes());
                account.data[TICKS_AT + PLACE * TICK_LEN..][..TICK_LEN].copy_from_slice(&tick);
                account.data[INITIALIZED_TICKS_AT] = 1;
                bench.svm.set_account(emptied, account).unwrap();
                let orders = orders_at(&bench, &emptied, PLACE);
                assert!(orders > 0, "{name}: orders on the tick");
                // The array's bit, in the pool's account or the extension.
                let (own, word_at, bit) = bit_of_array(index);
                assert_eq!(own, !of_the_extensions, "{name}: array {index}");
                let (bit_at, mask) = (word_at + (bit / 8) as usize, 1u8 << (bit % 8));
                let opened = MODULE
                    .open(&Candidate::account(key), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
                let pair = opened.pair();
                // Upward the price rises: token 1 goes in.
                let input = if up { pair.quote.mint } else { pair.base.mint };
                // The largest input the pool takes, by the module's quotes.
                let takes = |amount: u64| match quote(
                    &bench,
                    &*opened,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) {
                    Ok(_) => true,
                    Err(Refusal::NoDepth) => false,
                    Err(other) => panic!("{name}: up {up}: {amount}: {other}"),
                };
                let (mut most, mut none) = (1_000u64, 4_000_000_000_000_000u64);
                assert!(takes(most) && !takes(none), "{name}: up {up}");
                while none - most > 1 {
                    let middle = most + (none - most) / 2;
                    if takes(middle) {
                        most = middle;
                    } else {
                        none = middle;
                    }
                }
                let counts = seen.entry((of_the_extensions, up)).or_default();
                let just_under = [0u64, 1, 1_000, 1_000_000, 10_000_000]
                    .into_iter()
                    .map(|under| most - under);
                let parts = [4u64, 12, 20, 23]
                    .into_iter()
                    .map(|part| (u128::from(most) * u128::from(part) / 24) as u64);
                for amount in just_under.chain(parts) {
                    let pays = quote(
                        &bench,
                        &*opened,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    )
                    .unwrap_or_else(|refusal| panic!("{name}: up {up}: {amount}: {refusal}"));
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let what =
                            format!("{name}: up {up}, orders in array {index}, {amount} {mode:?}");
                        let asked = match mode {
                            Mode::ExactIn => amount,
                            Mode::ExactOut => pays.amount,
                        };
                        let quoted =
                            match quote(&bench, &*opened, &input, asked, mode, Walk::WIDEST) {
                                Ok(quoted) => quoted,
                                Err(Refusal::Unsupported(why)) => {
                                    assert!(
                                        mode == Mode::ExactOut && !opened.quotes_exact_out(&input),
                                        "{what}: {why}"
                                    );
                                    continue;
                                }
                                Err(other) => panic!("{what}: {other}"),
                            };
                        let (amount_in, amount_out) = amounts(mode, asked, quoted.amount);
                        let mut req =
                            request(&bench, &*opened, &input, amount_in, amount_out, mode);
                        req.walk_steps = quoted.walk_steps;
                        one_atom_short(&bench, &*opened, &req, past_the_limit(mode))
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let mut after = bench.clone();
                        let ran = swap(&mut after, &*opened, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: the module's leg: {why}"));
                        assert_eq!(
                            ran.leg
                                .swap
                                .accounts
                                .last()
                                .map(|meta| (meta.pubkey, meta.is_writable)),
                            Some((extension, true)),
                            "{what}: the leg names the extension last, writable"
                        );
                        holds(&after, &case, &*opened, &req, &ran, (amount_in, amount_out))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let quote_paid = (i128::from(amount_in), i128::from(amount_out));
                        assert_eq!(
                            (
                                -ran.outcome.token_delta(&ran.leg.source),
                                ran.outcome.token_delta(&ran.leg.destination)
                            ),
                            quote_paid,
                            "{what}: against the quote"
                        );
                        // What the swap left: of the orders, of the
                        // array's count, of the two bitmaps.
                        let left = orders_at(&after, &emptied, PLACE);
                        let counted = after.account(&emptied).unwrap().data[INITIALIZED_TICKS_AT];
                        let differ = |holder: &Address, from: usize, to: usize| {
                            let (was, is) = (
                                bench.account(holder).unwrap().data,
                                after.account(holder).unwrap().data,
                            );
                            (from..to)
                                .filter(|at| was[*at] != is[*at])
                                .map(|at| (at, was[at], is[at]))
                                .collect::<Vec<_>>()
                        };
                        let in_the_extension = differ(&extension, 0, 1_832);
                        let in_the_pools_own = differ(&key, 904, 904 + 128);
                        let nothing: Vec<(usize, u8, u8)> = Vec::new();
                        let read_only = extension_read_only(&ran.leg, &extension);
                        let sent = send_built(&mut bench.clone(), &*opened, &req, &read_only);
                        let ran_the_same = |sent: Result<Ran, String>| {
                            let outcome = sent
                                .unwrap_or_else(|why| panic!("{what}: read-only: {why}"))
                                .outcome;
                            assert_eq!(
                                (
                                    -outcome.token_delta(&ran.leg.source),
                                    outcome.token_delta(&ran.leg.destination)
                                ),
                                quote_paid,
                                "{what}: read-only"
                            );
                        };
                        if left > 0 {
                            assert!(left <= orders, "{what}: {left} of {orders} left");
                            assert_eq!(counted, 1, "{what}: the array's initialized ticks");
                            assert_eq!(in_the_extension, nothing, "{what}: the extension");
                            assert_eq!(in_the_pools_own, nothing, "{what}: the pool's own bitmap");
                            ran_the_same(sent);
                            counts.2 += 1;
                            continue;
                        }
                        // The orders whole: the array has no initialized
                        // tick, and its bit is cleared where it is.
                        assert_eq!(counted, 0, "{what}: the array's initialized ticks");
                        let before = bench
                            .account(if own { &key } else { &extension })
                            .unwrap()
                            .data[bit_at];
                        assert_ne!(before & mask, 0, "{what}: the array's bit before");
                        let cleared = [(bit_at, before, before & !mask)];
                        if of_the_extensions {
                            assert_eq!(in_the_extension, cleared, "{what}: the extension");
                            assert_eq!(in_the_pools_own, nothing, "{what}: the pool's own bitmap");
                            let why = sent.err().unwrap_or_else(|| {
                                panic!("{what}: read-only, the program wrote the extension")
                            });
                            assert!(
                                is_the_venues(&why, &program, NOT_MUTABLE),
                                "{what}: read-only: {why}"
                            );
                            written_bits.insert((up, bit_at, before, before & !mask));
                        } else {
                            assert_eq!(in_the_extension, nothing, "{what}: the extension");
                            assert_eq!(in_the_pools_own, cleared, "{what}: the pool's own bitmap");
                            ran_the_same(sent);
                        }
                        counts.0 += 1;
                        counts.1 += u32::from(mode == Mode::ExactOut);
                    }
                }
            }
        }
    }
    println!("orders taken whole, of them pinned, orders left: {seen:?}; {written_bits:?}");
    // The one bit of the extension a swap wrote, each way.
    assert_eq!(
        written_bits.into_iter().collect::<Vec<_>>(),
        [(false, 999, 0xa0, 0x20), (true, 40, 0x05, 0x04)],
        "the byte of the extension a swap wrote: downward, upward"
    );
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        [
            ((false, false), (20, 10, 16)),
            ((false, true), (20, 10, 16)),
            ((true, false), (20, 10, 16)),
            ((true, true), (20, 10, 16)),
        ],
        "by where the orders are (an array of the extension's) and the way (upward): swaps that \
         took the orders whole, of them with the output pinned, swaps that left some"
    );
}

/// **A tick of liquidity that a swap crosses out stays initialized**, and
/// empties no array: only limit orders taken whole do. Written: the pool
/// at the edge of its own bitmap ([`at_the_edge_of_its_bitmap`]), with the
/// first array the extension names (512 upward, −513 downward) holding
/// one initialized tick, on which half the pool's liquidity ends.
///
/// By the module's own quotes, the largest input the pool takes, one atom
/// less, and three parts of it, with the input pinned and with the output
/// pinned where the module prices it: the module's leg runs and pays the
/// quote to the atom. A swap that crosses the tick leaves the pool half
/// its liquidity; crossed or not, the array still counts its one tick,
/// the extension and the pool's own bitmap are as they were to the byte,
/// and the leg with the extension's address read-only runs and pays the
/// same.
#[test]
fn a_tick_of_liquidity_a_swap_crosses_out_stays_initialized() {
    /// The end of the program's scale of ticks.
    const MOST_TICK: i32 = 443_636;
    /// The place of the tick in its array, the pool's liquidity, and
    /// what of it ends on the tick.
    const PLACE: usize = 25;
    const LIQUIDITY: u128 = 1_000_000_000;
    const ENDS: u128 = 500_000_000;
    let (mut crossed, mut short, mut pinned) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            if 516 * state.array_span() > MOST_TICK {
                continue;
            }
            let spacing = i32::from(state.tick_spacing);
            let extension = dad_venue_raydium_clmm::program::bitmap_extension(&key).unwrap();
            for up in [true, false] {
                let (mut bench, arrays) =
                    at_the_edge_of_its_bitmap(&case, &fresh, &key, up, LIQUIDITY);
                // The extension's first array: one tick, where liquidity
                // ends. What a tick adds upward is taken off downward.
                let first = arrays[1];
                let mut account = bench.account(&first).unwrap();
                let start = i32::from_le_bytes(account.data[40..44].try_into().unwrap());
                account.data[TICKS_AT..INITIALIZED_TICKS_AT].fill(0);
                let at = TICKS_AT + PLACE * TICK_LEN;
                let upward = if up { -(ENDS as i128) } else { ENDS as i128 };
                account.data[at..at + 4]
                    .copy_from_slice(&(start + PLACE as i32 * spacing).to_le_bytes());
                account.data[at + 4..at + 20].copy_from_slice(&upward.to_le_bytes());
                account.data[at + 20..at + 36].copy_from_slice(&ENDS.to_le_bytes());
                account.data[INITIALIZED_TICKS_AT] = 1;
                bench.svm.set_account(first, account).unwrap();
                let opened = MODULE
                    .open(&Candidate::account(key), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
                let pair = opened.pair();
                let input = if up { pair.quote.mint } else { pair.base.mint };
                let takes = |amount: u64| match quote(
                    &bench,
                    &*opened,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) {
                    Ok(_) => true,
                    Err(Refusal::NoDepth) => false,
                    Err(other) => panic!("{name}: up {up}: {amount}: {other}"),
                };
                let (mut most, mut none) = (1_000u64, 4_000_000_000_000_000u64);
                assert!(takes(most) && !takes(none), "{name}: up {up}");
                while none - most > 1 {
                    let middle = most + (none - most) / 2;
                    if takes(middle) {
                        most = middle;
                    } else {
                        none = middle;
                    }
                }
                let parts = [6u64, 12, 18]
                    .into_iter()
                    .map(|part| (u128::from(most) * u128::from(part) / 24) as u64);
                for amount in [most, most - 1].into_iter().chain(parts) {
                    let pays = quote(
                        &bench,
                        &*opened,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    )
                    .unwrap_or_else(|refusal| panic!("{name}: up {up}: {amount}: {refusal}"));
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let what = format!("{name}: up {up}, {amount} {mode:?}");
                        let asked = match mode {
                            Mode::ExactIn => amount,
                            Mode::ExactOut => pays.amount,
                        };
                        let quoted =
                            match quote(&bench, &*opened, &input, asked, mode, Walk::WIDEST) {
                                Ok(quoted) => quoted,
                                Err(Refusal::Unsupported(why)) => {
                                    assert!(
                                        mode == Mode::ExactOut && !opened.quotes_exact_out(&input),
                                        "{what}: {why}"
                                    );
                                    continue;
                                }
                                Err(other) => panic!("{what}: {other}"),
                            };
                        let (amount_in, amount_out) = amounts(mode, asked, quoted.amount);
                        let mut req =
                            request(&bench, &*opened, &input, amount_in, amount_out, mode);
                        req.walk_steps = quoted.walk_steps;
                        let mut after = bench.clone();
                        let ran = swap(&mut after, &*opened, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: the module's leg: {why}"));
                        holds(&after, &case, &*opened, &req, &ran, (amount_in, amount_out))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let quote_paid = (i128::from(amount_in), i128::from(amount_out));
                        assert_eq!(
                            (
                                -ran.outcome.token_delta(&ran.leg.source),
                                ran.outcome.token_delta(&ran.leg.destination)
                            ),
                            quote_paid,
                            "{what}: against the quote"
                        );
                        // Crossed, the pool has the liquidity that did
                        // not end on the tick.
                        let left = PoolState::decode(&after.account(&key).unwrap().data)
                            .unwrap()
                            .liquidity;
                        assert!(
                            left == LIQUIDITY || left == LIQUIDITY - ENDS,
                            "{what}: a liquidity of {left}"
                        );
                        // The tick is initialized all the same.
                        assert_eq!(
                            after.account(&first).unwrap().data[INITIALIZED_TICKS_AT],
                            1,
                            "{what}: the array's initialized ticks"
                        );
                        assert_eq!(
                            after.account(&extension),
                            bench.account(&extension),
                            "{what}: the extension after the swap"
                        );
                        assert_eq!(
                            after.account(&key).unwrap().data[904..904 + 128],
                            bench.account(&key).unwrap().data[904..904 + 128],
                            "{what}: the pool's own bitmap after the swap"
                        );
                        let read_only = extension_read_only(&ran.leg, &extension);
                        let outcome = send_built(&mut bench.clone(), &*opened, &req, &read_only)
                            .unwrap_or_else(|why| panic!("{what}: read-only: {why}"))
                            .outcome;
                        assert_eq!(
                            (
                                -outcome.token_delta(&ran.leg.source),
                                outcome.token_delta(&ran.leg.destination)
                            ),
                            quote_paid,
                            "{what}: read-only"
                        );
                        if left == LIQUIDITY {
                            short += 1;
                        } else {
                            crossed += 1;
                            pinned += u32::from(mode == Mode::ExactOut);
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        (crossed, pinned, short),
        (24, 12, 16),
        "swaps that crossed the tick, of them with the output pinned, swaps that ended short of it"
    );
}

/// **An account of the program's own at the extension's address is the
/// extension at an extension's length, to the byte.** The program makes
/// an extension of 1,832 bytes, and every recorded one is that long. At
/// that address it takes an account of any other length for no
/// extension, whoever owns it: the state is written, on the pools whose
/// ticks are close enough together, priced in the first array past each
/// end of their own bitmap, where a swap needs the extension before it
/// reads a tick, with the recorded extension a byte shorter, whole, and
/// a byte longer.
///
/// Whole, the module quotes, and its leg runs and pays the quote to the
/// atom. A byte shorter or a byte longer, the module has no quote and no
/// leg (`degenerate`: the extension does not read), and the program
/// refuses the leg built on the whole one for the extension it does not
/// find (`MissingTickArrayBitmapExtensionAccount`).
///
/// The same account on the pool as recorded, priced inside its own
/// bitmap, where a swap needs no extension: the module has no quote
/// either, and there the program runs the leg built on the whole one and
/// pays its quote, as it does at an address that holds no extension. The
/// module refuses on that state a swap the program would run.
#[test]
fn the_programs_own_account_is_the_extension_at_its_length_to_the_byte() {
    /// The end of the program's scale of ticks.
    const MOST_TICK: i32 = 443_636;
    let program = MODULE.info().program;
    let (mut paid, mut refused, mut run_unquoted) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            let span = state.array_span();
            let reach = 512 * span;
            if reach + 4 * span > MOST_TICK {
                continue;
            }
            let extension = dad_venue_raydium_clmm::program::bitmap_extension(&key).unwrap();
            // Inside its own bitmap, as recorded.
            for input in mints(&*pool) {
                let amount = 10_000_000;
                let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .unwrap_or_else(|refusal| panic!("{name}: {input}: {refusal}"));
                let mut req = request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                req.walk_steps = quoted.walk_steps;
                let leg = pool
                    .leg(&req, &fresh.chain(), &fresh.clock())
                    .unwrap_or_else(|decline| panic!("{name}: {input}: {decline}"));
                for len in [1_831usize, 1_833] {
                    let what = format!("{name}: {input} as recorded, {len} bytes");
                    let mut written = fresh.clone();
                    let mut resized = written.account(&extension).unwrap();
                    resized.data.resize(len, 0);
                    written.svm.set_account(extension, resized).unwrap();
                    let opened = MODULE
                        .open(&Candidate::account(key), &written.chain())
                        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                    match quote(
                        &written,
                        &*opened,
                        &input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    ) {
                        Err(Refusal::Degenerate(why)) if why.contains("does not read") => {}
                        other => panic!("{what}: {other:?}"),
                    }
                    let ran = send_built(&mut written.clone(), &*pool, &req, &leg)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    assert_eq!(
                        ran.outcome.token_delta(&leg.destination),
                        i128::from(quoted.amount),
                        "{what}: received against the quote of the pool as recorded"
                    );
                    run_unquoted += 1;
                }
            }
            for tick in [reach, -reach - 1] {
                let mut bench = fresh.clone();
                priced_at(&mut bench, &key, tick);
                let recorded = bench.account(&extension).unwrap();
                assert_eq!(
                    (recorded.owner, recorded.data.len()),
                    (program, 1_832),
                    "{name}: the recorded extension"
                );
                let whole = MODULE
                    .open(&Candidate::account(key), &bench.chain())
                    .unwrap_or_else(|refusal| panic!("{name}: at tick {tick}: {refusal}"));
                for input in mints(&*pool) {
                    let amount = 10_000_000;
                    // Where the pool, with its extension whole, has a
                    // quote that way.
                    let Ok(quoted) =
                        quote(&bench, &*whole, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    else {
                        continue;
                    };
                    let mut req = request(
                        &bench,
                        &*whole,
                        &input,
                        amount,
                        quoted.amount,
                        Mode::ExactIn,
                    );
                    req.walk_steps = quoted.walk_steps;
                    let leg = whole
                        .leg(&req, &bench.chain(), &bench.clock())
                        .unwrap_or_else(|decline| panic!("{name}: at tick {tick}: {decline}"));
                    for len in [1_831usize, 1_832, 1_833] {
                        let what = format!("{name}: {input} at tick {tick}, {len} bytes");
                        let mut data = recorded.data.clone();
                        data.resize(len, 0);
                        let mut written = bench.clone();
                        let resized = solana_account::Account {
                            data,
                            ..recorded.clone()
                        };
                        written.svm.set_account(extension, resized).unwrap();
                        let opened = MODULE
                            .open(&Candidate::account(key), &written.chain())
                            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                        let answer = quote(
                            &written,
                            &*opened,
                            &input,
                            amount,
                            Mode::ExactIn,
                            Walk::WIDEST,
                        );
                        if len == 1_832 {
                            assert_eq!(answer, Ok(quoted), "{what}");
                            let mut after = written.clone();
                            let ran = swap(&mut after, &*opened, &req)
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                                .ran()
                                .unwrap_or_else(|why| panic!("{what}: the module's leg: {why}"));
                            assert_eq!(ran.leg, leg, "{what}");
                            holds(&after, &case, &*opened, &req, &ran, (amount, quoted.amount))
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            assert_eq!(
                                ran.outcome.token_delta(&ran.leg.destination),
                                i128::from(quoted.amount),
                                "{what}: received against the quote"
                            );
                            paid += 1;
                            continue;
                        }
                        match answer {
                            Err(Refusal::Degenerate(why)) if why.contains("does not read") => {}
                            other => panic!("{what}: {other:?}"),
                        }
                        assert!(
                            opened
                                .leg(&req, &written.chain(), &written.clock())
                                .is_err(),
                            "{what}: a leg"
                        );
                        let why = send_built(&mut written.clone(), &*whole, &req, &leg)
                            .err()
                            .unwrap_or_else(|| panic!("{what}: the program swapped"));
                        assert!(is_the_venues(&why, &program, NO_EXTENSION), "{what}: {why}");
                        refused += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        (paid, refused, run_unquoted),
        (2, 4, 8),
        "swaps paid with the extension whole, refused by both a byte short or over; inside the \
         pool's own bitmap, swaps with no quote that the program ran"
    );
}

/// **Writes a transfer fee on a Token-2022 mint that carries the
/// extension**: `older` basis points from the start, `newer` from `epoch`,
/// with no ceiling. The authorities and what is withheld stay as they
/// are.
fn write_transfer_fee(bench: &mut Bench, mint: &Address, older: u16, epoch: u64, newer: u16) {
    let mut account = bench.account(mint).unwrap();
    let data = &mut account.data;
    let mut at = 166;
    let value = loop {
        let kind = u16::from_le_bytes([data[at], data[at + 1]]);
        let len = usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
        assert_ne!(kind, 0, "{mint}: no transfer fee extension");
        if kind == 1 {
            assert_eq!(len, 108, "{mint}");
            break at + 4;
        }
        at += 4 + len;
    };
    for (place, from, bps) in [(72, 0u64, older), (90, epoch, newer)] {
        let at = value + place;
        data[at..at + 8].copy_from_slice(&from.to_le_bytes());
        data[at + 8..at + 16].copy_from_slice(&u64::MAX.to_le_bytes());
        data[at + 16..at + 18].copy_from_slice(&bps.to_le_bytes());
    }
    bench.svm.set_account(*mint, account).unwrap();
}

/// **A mint that withholds a fee on every transfer is priced by the
/// module as the program moves it, and the program pays the quote to the
/// atom.** The recorded pool with a mint under Token-2022 that carries the
/// transfer fee extension, at no fee, is written with a fee of 1% on that
/// mint: in force, and from the next epoch on. Each way and in each mode
/// the module prices: the swap built at its quote runs, the trader gives
/// and receives what it said, and the program's event says what it
/// withheld for the mint: the fee in force, nothing from the next epoch.
/// An exact-out where the pool takes its fee from the output is not
/// priced, as on any pool.
#[test]
fn a_mint_that_withholds_a_fee_on_transfer_is_priced_and_the_program_pays_the_quote() {
    let (mut withheld_paid, mut unwithheld_paid) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let pair = pool.pair();
            for (side, mint) in [pair.base, pair.quote].into_iter().enumerate() {
                let held = fresh.account(&mint.mint).unwrap();
                if held.owner != dad_token::address::TOKEN_2022_PROGRAM
                    || !matches!(
                        dad_token::mint::transfer_fee_config(&held.data),
                        Ok(Some(_))
                    )
                    || name == "raydium-clmm-transfer-fee"
                {
                    continue;
                }
                let epoch = fresh.clock().epoch;
                for (when, older, from) in
                    [("in force", 100, 0), ("from the next epoch", 0, epoch + 1)]
                {
                    let mut written_bench = fresh.clone();
                    write_transfer_fee(&mut written_bench, &mint.mint, older, from, 100);
                    let written = MODULE
                        .open(&Candidate::account(pool.key()), &written_bench.chain())
                        .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
                    for input in mints(&*written) {
                        let amount = 10_000_000;
                        let what =
                            format!("{name}: a fee of 1% on {} {when}, {input} in", mint.mint);
                        let bought = quote(
                            &written_bench,
                            &*written,
                            &input,
                            amount,
                            Mode::ExactIn,
                            Walk::WIDEST,
                        )
                        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                        for mode in [Mode::ExactIn, Mode::ExactOut] {
                            let what = format!("{what}, {mode:?}");
                            let asked = match mode {
                                Mode::ExactIn => amount,
                                Mode::ExactOut => bought.amount / 2,
                            };
                            let quoted = match quote(
                                &written_bench,
                                &*written,
                                &input,
                                asked,
                                mode,
                                Walk::WIDEST,
                            ) {
                                Ok(quoted) => quoted,
                                Err(Refusal::Unsupported(_))
                                    if mode == Mode::ExactOut
                                        && !written.quotes_exact_out(&input) =>
                                {
                                    continue;
                                }
                                Err(refusal) => panic!("{what}: {refusal}"),
                            };
                            let (give, get) = match mode {
                                Mode::ExactIn => (asked, quoted.amount),
                                Mode::ExactOut => (quoted.amount, asked),
                            };
                            let mut bench = written_bench.clone();
                            let mut req = request(&bench, &*written, &input, give, get, mode);
                            req.walk_steps = quoted.walk_steps;
                            let ran = swap(&mut bench, &*written, &req)
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                                .ran()
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            holds(&bench, &case, &*written, &req, &ran, (give, get))
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            let given = -ran.outcome.token_delta(&ran.leg.source);
                            let received = ran.outcome.token_delta(&ran.leg.destination);
                            assert_eq!(
                                (given, received),
                                (i128::from(give), i128::from(get)),
                                "{what}: given and received against the quote"
                            );
                            let event = swap_event(&ran.outcome.logs);
                            assert_eq!(
                                event.transfer_fees[1 - side],
                                0,
                                "{what}: withheld on the other mint"
                            );
                            if older == 0 {
                                assert_eq!(event.transfer_fees[side], 0, "{what}: withheld");
                                unwithheld_paid += 1;
                            } else {
                                assert!(event.transfer_fees[side] > 0, "{what}: nothing withheld");
                                withheld_paid += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{withheld_paid} paid with the fee withheld, {unwithheld_paid} with none");
    assert_eq!(
        (withheld_paid, unwithheld_paid),
        (4, 4),
        "swaps paid at the quote with the fee in force, from the next epoch"
    );
}

/// A swap of the dynamic-fee sequence.
#[derive(Clone, Copy)]
enum Step {
    /// So many atoms of the pool's base are sold.
    Sell(u64),
    /// So many thousandths of the quote the sales paid so far, and the
    /// swaps back have not spent, are swapped back.
    Back(u64),
}

/// The sequence: the seconds the clock is moved on before a swap, and the
/// swap. The pool's filter period is 180 seconds and its decay period
/// 3,600: the proof reads both from the pool, and counts the swaps that
/// meet them to the second.
const SEQUENCE: [(u32, Step); 16] = [
    // The reference is zero: the fee counts the groups from the start.
    (0, Step::Sell(6_000_000_000_000)),
    // Inside the filter period nothing moves: the groups are still
    // counted from where the first swap started, each way.
    (5, Step::Sell(12_000_000_000_000)),
    (5, Step::Back(600)),
    // The filter period to the second: the reference is the accumulator
    // reduced, and the groups are counted from here.
    (170, Step::Sell(9_000_000_000_000)),
    // A second short of it: nothing moves.
    (179, Step::Back(700)),
    (1, Step::Sell(4_000_000_000_000)),
    // Reduced again with no group crossed: a rate that is not whole.
    (200, Step::Sell(1_000_000_000)),
    (300, Step::Back(300)),
    // A second short of the decay period: reduced.
    (3_599, Step::Sell(8_000_000_000_000)),
    // The decay period to the second: zero.
    (3_600, Step::Sell(5_000_000_000_000)),
    // To the accumulator's maximum, and on at it.
    (0, Step::Sell(40_000_000_000_000)),
    (30, Step::Back(900)),
    (400, Step::Sell(20_000_000_000_000)),
    (4_000, Step::Back(500)),
    (0, Step::Sell(2_000_000_000_000)),
    (181, Step::Back(1_000)),
];

/// The pool of the dynamic-fee case on a bench, as the swaps of a proof
/// leave it.
#[derive(Clone)]
struct Lab {
    name: String,
    case: Case,
    bench: Bench,
    /// The pool, its base (token 0, the side whose sale moves the price
    /// down) and its quote (token 1, the side the fee is taken from).
    key: Address,
    base: Address,
    quote: Address,
    /// The pool's one tick array, and the first tick it holds.
    array: Address,
    first_tick: i32,
    /// The quote the sales of the sequence paid and its swaps back have
    /// not spent.
    held: u64,
}

/// What a swap did, as the program wrote it in the pool.
struct Swapped {
    input: Address,
    amount: u64,
    quoted: dad_venue::Quoted,
    ran: Ran,
    /// The seconds since the pool's dynamic fee was last moved, when the
    /// swap started.
    elapsed: u64,
    before: PoolState,
    after: PoolState,
}

impl Lab {
    fn new() -> Lab {
        let (name, case, bench) = recorded("raydium-clmm-dynamic-fee").remove(0);
        let pool = pools(&case, &bench).remove(0);
        let pair = pool.pair();
        let (array, first_tick) = case
            .accounts
            .iter()
            .find(|(_, account)| {
                MODULE.info().role(&account.owner, &account.data) == Some(Role::Array)
                    && account.data.len() == 10_240
            })
            .map(|(key, account)| {
                (
                    *key,
                    i32::from_le_bytes(account.data[40..44].try_into().unwrap()),
                )
            })
            .expect("the pool's tick array");
        Lab {
            name,
            case,
            key: pool.key(),
            base: pair.base.mint,
            quote: pair.quote.mint,
            bench,
            array,
            first_tick,
            held: 0,
        }
    }

    fn pool(&self) -> Arc<dyn Pool> {
        MODULE
            .open(&Candidate::account(self.key), &self.bench.chain())
            .unwrap_or_else(|refusal| panic!("{}: {refusal}", self.name))
    }

    /// The pool, as the program has it now.
    fn state(&self) -> PoolState {
        PoolState::decode(&self.bench.account(&self.key).unwrap().data).unwrap()
    }

    fn fee(&self) -> dad_venue_raydium_clmm::accounts::DynamicFee {
        self.state().dynamic_fee.unwrap()
    }

    /// Whether the pool's price is exactly `tick`'s.
    fn on_the_price_of(&self, tick: i32) -> bool {
        Some(self.state().sqrt_price) == sqrt_price_at_tick(tick)
    }

    /// What the program holds at `tick` of the pool's tick array: the
    /// limit orders still to fill there (the orders placed and what is
    /// left of the ones partly filled), and the liquidity that starts or
    /// ends on it. A tick is 168 bytes: its liquidity at 20, its orders
    /// at 124 and 132.
    fn tick(&self, tick: i32) -> (u64, u128) {
        let data = self.bench.account(&self.array).unwrap().data;
        let spacing = i32::from(self.state().tick_spacing);
        let at = 44 + ((tick - self.first_tick) / spacing) as usize * 168;
        assert_eq!(
            data[at..at + 4],
            if data[at..at + 168] == [0; 168] {
                [0; 4]
            } else {
                tick.to_le_bytes()
            },
            "the tick at its place in the array"
        );
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        (
            word(at + 124) + word(at + 132),
            u128::from_le_bytes(data[at + 20..at + 36].try_into().unwrap()),
        )
    }

    /// Writes liquidity on `tick` of the pool's tick array: what starts
    /// or ends there (`gross`) and what the liquidity in range changes by
    /// when the price crosses it upward (`net`). A state the test makes.
    fn write_liquidity(&mut self, tick: i32, gross: u128, net: i128) {
        let mut account = self.bench.account(&self.array).unwrap();
        let spacing = i32::from(self.state().tick_spacing);
        let at = 44 + ((tick - self.first_tick) / spacing) as usize * 168;
        account.data[at..at + 4].copy_from_slice(&tick.to_le_bytes());
        account.data[at + 4..at + 20].copy_from_slice(&net.to_le_bytes());
        account.data[at + 20..at + 36].copy_from_slice(&gross.to_le_bytes());
        self.bench.svm.set_account(self.array, account).unwrap();
    }

    /// **A swap of `amount` of `input`**, quoted on the pool as it is,
    /// refused asked one atom more, run with no slippage, paid to the
    /// atom and held to what every swap is held to.
    fn swap(&mut self, input: Address, amount: u64, what: &str) -> Swapped {
        let what = format!("{}: {what}: {amount} of {input}", self.name);
        let pool = self.pool();
        let before = self.state();
        let elapsed = self.bench.clock().unix_timestamp as u64
            - before.dynamic_fee.unwrap().last_update_timestamp;
        let quoted = quote(
            &self.bench,
            &*pool,
            &input,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let mut req = request(
            &self.bench,
            &*pool,
            &input,
            amount,
            quoted.amount,
            Mode::ExactIn,
        );
        req.walk_steps = quoted.walk_steps;
        one_atom_short(&self.bench, &*pool, &req, TOO_LITTLE_PAID)
            .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
        let was = counted(&self.bench, &self.key);
        let ran = swap(&mut self.bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
        holds(
            &self.bench,
            &self.case,
            &*pool,
            &req,
            &ran,
            (amount, quoted.amount),
        )
        .unwrap_or_else(|why| panic!("{what}: {why}"));
        the_fee_is_the_programs(&what, &self.bench, &*pool, &input, &was, &quoted, &ran);
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(quoted.amount),
            "{what}: received against the quote"
        );
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.source),
            -i128::from(amount),
            "{what}: given"
        );
        Swapped {
            input,
            amount,
            quoted,
            ran,
            elapsed,
            before,
            after: self.state(),
        }
    }

    /// The module refuses `amount` of `input`, and the program refuses
    /// the same swap sent for one atom, with an error of its own.
    fn refused_by_both(&self, input: Address, amount: u64, what: &str) {
        let what = format!("{}: {what}: {amount} of {input}", self.name);
        let pool = self.pool();
        match quote(
            &self.bench,
            &*pool,
            &input,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        ) {
            Err(Refusal::NoDepth) => {}
            other => panic!("{what}: {other:?}"),
        }
        let mut bench = self.bench.clone();
        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
        let why = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .outcome
            .err()
            .unwrap_or_else(|| panic!("{what}: the module refuses and the program paid"));
        assert!(
            is_the_venues(&why, &MODULE.info().program, CANNOT_FILL),
            "{what}: {why}"
        );
    }

    /// **`want` of the other side, pinned**, for `input`: the module
    /// prices it on the pool as it is, the program takes exactly that and
    /// pays exactly `want`, and allowed one atom less it refuses. The lab
    /// is left as it was; the answer is the quote, and the lab after the
    /// swap.
    fn pinned(&self, input: Address, want: u64, what: &str) -> (dad_venue::Quoted, Lab) {
        let what = format!("{}: {what}: {want} pinned, for {input}", self.name);
        let pool = self.pool();
        let quoted = quote(
            &self.bench,
            &*pool,
            &input,
            want,
            Mode::ExactOut,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
        let mut after = self.clone();
        let mut req = request(
            &after.bench,
            &*pool,
            &input,
            quoted.amount,
            want,
            Mode::ExactOut,
        );
        req.walk_steps = quoted.walk_steps;
        one_atom_short(&self.bench, &*pool, &req, TOO_MUCH_TAKEN)
            .unwrap_or_else(|why| panic!("{what}: one atom less: {why}"));
        let ran = swap(&mut after.bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: for {}: {why}", quoted.amount));
        holds(
            &after.bench,
            &after.case,
            &*pool,
            &req,
            &ran,
            (quoted.amount, want),
        )
        .unwrap_or_else(|why| panic!("{what}: {why}"));
        the_fee_is_the_programs(
            &what,
            &after.bench,
            &*pool,
            &input,
            &counted(&self.bench, &self.key),
            &quoted,
            &ran,
        );
        assert_eq!(
            ran.leg.swap.data[16..24],
            quoted.amount.to_le_bytes(),
            "{what}: the most the leg lets the program take"
        );
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(want),
            "{what}: received"
        );
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.source),
            -i128::from(quoted.amount),
            "{what}: given against the quote"
        );
        (quoted, after)
    }

    /// The input and the amount of a step of the sequence, on the lab as
    /// it is.
    fn amount_of(&self, step: Step) -> (Address, u64) {
        match step {
            Step::Sell(amount) => (self.base, amount),
            Step::Back(thousandths) => (
                self.quote,
                (u128::from(self.held) * u128::from(thousandths) / 1_000) as u64,
            ),
        }
    }

    /// Swap `turn` of the sequence: the clock moved on, then the swap.
    fn step(&mut self, turn: usize) -> Swapped {
        let (wait, step) = SEQUENCE[turn];
        self.bench.advance(wait);
        let (input, amount) = self.amount_of(step);
        let swapped = self.swap(input, amount, &format!("swap {turn}, after {wait} s"));
        match step {
            Step::Sell(_) => self.held += swapped.quoted.amount,
            Step::Back(_) => self.held -= amount,
        }
        swapped
    }

    /// The first `swaps` swaps of the sequence.
    fn play(&mut self, swaps: usize) {
        for turn in 0..swaps {
            self.step(turn);
        }
    }
}

/// **A dynamic fee follows the program through a sequence of swaps.** The
/// fee of such a pool moves with the groups of ticks a swap crosses and
/// with the time since: swaps one after the other, each way, are each
/// quoted on the pool as the swap before left it, and each paid to the
/// atom.
///
/// What the sequence met is counted from the pool's own account: its two
/// periods, the seconds since its fee was last moved when each swap
/// started, and what the program wrote after it. A swap inside the
/// filter period leaves the pool's timestamp alone; one at the period to
/// the second moves it, and one a second short does not; a second short
/// of the decay period the reference is the accumulator reduced, and at
/// it to the second it is zero.
#[test]
fn a_dynamic_fee_follows_the_program_through_a_sequence() {
    let mut lab = Lab::new();
    let name = lab.name.clone();
    let recorded = lab.fee();
    let (filter, decay) = (
        u64::from(recorded.filter_period),
        u64::from(recorded.decay_period),
    );
    assert_eq!((filter, decay), (180, 3_600), "{name}: the pool's periods");
    let spacing = i32::from(lab.state().tick_spacing);
    // The module's own count of the turns it walked, and the swaps whose
    // leg burnt more than it declared from them.
    let (mut turns, mut over, mut furthest) = (0, 0, 0);
    // Each leg whose instructions burnt more than it declared: what it
    // declared, and what they burnt.
    let mut passed = Vec::new();
    // What the program wrote.
    let (mut crossed, mut filtered, mut reduced, mut zeroed, mut at_most) = (0, 0, 0, 0, 0);
    // The swaps that started on a border, to the second, by the pool's
    // own periods and timestamp.
    let (mut short_of_filter, mut at_filter, mut short_of_decay, mut at_decay, mut past_decay) =
        (0, 0, 0, 0, 0);
    // The swaps that leave a reference of zero where the accumulator was
    // not: only there does zero say the decay period was met.
    let mut zeroed_from_something = 0;
    for (turn, (wait, _)) in SEQUENCE.into_iter().enumerate() {
        let swapped = lab.step(turn);
        let (before, after) = (
            swapped.before.dynamic_fee.unwrap(),
            swapped.after.dynamic_fee.unwrap(),
        );
        let elapsed = swapped.elapsed;
        let what = format!(
            "{name}: swap {turn}, {} of {} after {} s",
            swapped.amount, swapped.input, wait
        );
        turns += swapped.quoted.walk_steps.unwrap();
        if swapped.ran.over_declared_permille() > 0 {
            over += 1;
            furthest = furthest.max(swapped.ran.over_declared_permille());
        }
        if swapped.ran.leg_units() > u64::from(swapped.ran.leg.compute_units) {
            passed.push((swapped.ran.leg.compute_units, swapped.ran.leg_units()));
        }
        let (tick, tick_after) = (swapped.before.tick_current, swapped.after.tick_current);
        crossed += u32::from(tick.div_euclid(spacing) != tick_after.div_euclid(spacing));
        // The program moved its timestamp exactly where the seconds
        // since are no fewer than the filter period.
        let moved = after.last_update_timestamp != before.last_update_timestamp;
        assert_eq!(moved, elapsed >= filter, "{what}: {elapsed} s since");
        if moved {
            assert_eq!(
                after.last_update_timestamp,
                lab.bench.clock().unix_timestamp as u64,
                "{what}"
            );
            // And its reference is zero exactly from the decay period
            // on, where there was an accumulator to reduce.
            if before.volatility_accumulator > 0 {
                assert_eq!(
                    after.volatility_reference == 0,
                    elapsed >= decay,
                    "{what}: {elapsed} s since"
                );
            }
        }
        if !moved {
            filtered += 1;
        } else if after.volatility_reference == 0 {
            zeroed += 1;
            zeroed_from_something += u32::from(before.volatility_accumulator > 0);
        } else {
            reduced += 1;
        }
        short_of_filter += u32::from(elapsed + 1 == filter);
        at_filter += u32::from(elapsed == filter);
        short_of_decay += u32::from(elapsed + 1 == decay);
        at_decay += u32::from(elapsed == decay);
        past_decay += u32::from(elapsed > decay);
        at_most += u32::from(after.volatility_accumulator == after.max_volatility_accumulator);
        println!(
            "{what}: {} out, fee {}, {:?} turns, {elapsed} s since the fee moved, tick {tick} \
             to {tick_after}, reference {} from group {}, accumulator {}, declared {} and \
             burnt {}",
            swapped.quoted.amount,
            swapped.quoted.fee_amount,
            swapped.quoted.walk_steps,
            after.volatility_reference,
            after.tick_spacing_index_reference,
            after.volatility_accumulator,
            swapped.ran.leg.compute_units,
            swapped.ran.leg_units()
        );
    }
    assert_eq!(
        (crossed, filtered, reduced, zeroed, at_most),
        (14, 6, 7, 3, 3),
        "swaps that crossed a group, inside the filter period, with the reference reduced, \
         with it zero, ending at the maximum"
    );
    assert_eq!(
        (
            short_of_filter,
            at_filter,
            short_of_decay,
            at_decay,
            past_decay
        ),
        (1, 2, 1, 1, 2),
        "swaps a second short of the filter period, at it to the second, a second short of \
         the decay period, at it to the second, past it"
    );
    assert_eq!(
        zeroed_from_something, 2,
        "swaps that left a reference of zero from an accumulator that was not"
    );
    // The module's own numbers: the turns it walked, and the swaps whose
    // leg burnt more than the model declares from them, the furthest in
    // thousandths: none, at 12,300 units a turn on a pool with a dynamic
    // fee. `holds` held each to no more than its leg declares.
    assert_eq!(
        (turns, over, furthest),
        (45, 0, 0),
        "turns, legs that burnt more than they declared, the furthest in thousandths"
    );
    assert_eq!(
        passed,
        [],
        "the legs that burnt more than they declared: declared, burnt"
    );
}

/// **A pinned output on a pool with a dynamic fee takes what the module
/// quoted.** Each swap back of the sequence is asked again with its
/// output pinned, on the pool as the swaps before left it: what the
/// exact-in swap pays, a little less, a half and a seventh. The rate of
/// each turn is the dynamic one, as for a swap that pins its input.
///
/// Then into a tick's limit orders: after two sales and past the filter
/// period, the outputs that end in the orders of the tick above the
/// price, which a turn at a dynamic rate reaches. The orders are filled
/// at that turn's rate, with the output pinned.
#[test]
fn a_pinned_output_on_a_dynamic_fee_takes_what_the_module_quoted() {
    let mut lab = Lab::new();
    let (mut ran_all, mut above_the_configs_rate) = (0, 0);
    for (turn, (wait, step)) in SEQUENCE.into_iter().enumerate() {
        if let Step::Back(_) = step {
            let mut then = lab.clone();
            then.bench.advance(wait);
            let (input, amount) = then.amount_of(step);
            let pays = quote(
                &then.bench,
                &*then.pool(),
                &input,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap()
            .amount;
            for want in [pays, pays - 12_345, pays / 2, pays / 7] {
                let (quoted, after) = then.pinned(input, want, &format!("before swap {turn}"));
                // The accumulator the program left says a turn was priced
                // above the config's rate.
                above_the_configs_rate += u32::from(after.fee().volatility_accumulator > 0);
                println!(
                    "{}: before swap {turn}: {want} pinned takes {}, {:?} turns, accumulator {}",
                    lab.name,
                    quoted.amount,
                    quoted.walk_steps,
                    after.fee().volatility_accumulator
                );
                ran_all += 1;
            }
        }
        lab.step(turn);
    }
    assert_eq!(
        (ran_all, above_the_configs_rate),
        (24, 23),
        "pinned outputs, of which the last turn was above the config's rate"
    );

    // Into the orders of the tick above the price.
    let mut lab = Lab::new();
    lab.play(2);
    lab.bench.advance(200);
    let (orders, _) = lab.tick(ORDERS_ABOVE);
    assert_eq!(orders, 8_247, "the orders left on the tick");
    // The most the pool pays upward from here: everything up to the
    // tick, and its orders.
    let most = lab
        .clone()
        .swap(lab.quote, MOST_UP_AFTER_TWO, "the most upward");
    assert_eq!(most.quoted.amount, 17_488_906_174_774);
    assert!(most.quoted.walk_steps.unwrap() > 1);
    lab.refused_by_both(lab.quote, MOST_UP_AFTER_TWO + 1, "one atom more");
    let mut filled = 0;
    for less in [0u64, 1, 4_000, 8_246, 8_247, 20_000] {
        let want = most.quoted.amount - less;
        let (quoted, after) = lab.pinned(lab.quote, want, "into the orders");
        let (left, _) = after.tick(ORDERS_ABOVE);
        // What is not taken of the orders is left on the tick.
        assert_eq!(left, less.min(orders), "{want} pinned: the orders left");
        // A swap that takes any of the orders ends on the tick's price;
        // one that leaves the tick's price above it took none.
        if less != orders {
            assert_eq!(
                after.on_the_price_of(ORDERS_ABOVE),
                less < orders,
                "{want} pinned: the price the swap ends at"
            );
        }
        assert!(after.fee().volatility_accumulator > 0, "{want} pinned");
        filled += u32::from(left < orders);
        println!(
            "{}: {want} pinned takes {} in {:?} turns, {left} of the orders left",
            lab.name, quoted.amount, quoted.walk_steps
        );
    }
    assert_eq!(filled, 4, "pinned outputs that filled orders");
}

/// The tick above the recorded price, where the pool's one position ends
/// and limit orders are left; the tick below it where that position
/// starts; and the ticks between that hold orders and no liquidity.
const ORDERS_ABOVE: i32 = 114_840;
const POSITION_STARTS: i32 = 112_920;
const ORDERS_BELOW: i32 = 113_280;
const ORDERS_FIRST_DOWN: i32 = 114_720;

/// The most of the quote the pool takes upward after the first two swaps
/// of the sequence and 200 seconds: up to the tick above, and its orders.
const MOST_UP_AFTER_TWO: u64 = 1_813_869_332_768_216_172;

/// **Downward, a turn at the accumulator's maximum stops on a tick, and
/// the swap goes on.** At its maximum the fee no longer stops a turn at
/// each group of ticks: the turn runs to the next tick, and the group the
/// swap is in is counted again from there. The state is the program's
/// own: a sale, an hour, a swap back up over nine groups, which leaves
/// the accumulator at its maximum, then a sale inside the filter period,
/// through the tick whose orders the sequence never reaches.
#[test]
fn downward_at_the_maximum_a_turn_stops_on_a_tick_and_the_swap_goes_on() {
    let mut lab = Lab::new();
    let (base, quote_mint) = (lab.base, lab.quote);
    lab.swap(base, 58_538_705_142_183, "a sale to start from");
    assert_eq!(lab.state().tick_current, 113_390);
    lab.bench.advance(3_600);
    lab.swap(
        quote_mint,
        4_314_331_576_210_100_223,
        "back up, an hour later",
    );
    let fee = lab.fee();
    assert_eq!(lab.state().tick_current, 114_500);
    assert_eq!(
        (
            fee.volatility_reference,
            fee.tick_spacing_index_reference,
            fee.volatility_accumulator
        ),
        (0, 944, fee.max_volatility_accumulator),
        "the reference, its group, the accumulator at its maximum"
    );
    lab.bench.advance(10);
    assert_eq!(lab.tick(ORDERS_BELOW), (100_000_000_000_000, 0));
    // The sales, by where they end: short of the tick, on its price,
    // then past it by more and more groups.
    let (mut seen, mut beside) = (Vec::new(), Vec::new());
    for amount in [
        48_540_511_390_046u64,
        48_954_364_666_053,
        49_369_628_720_451,
        52_273_854_234_385,
        56_440_419_474_246,
        61_467_873_776_216,
        63_571_565_076_495,
    ] {
        let mut then = lab.clone();
        let swapped = then.swap(base, amount, "down, at the maximum");
        // What the leg declared and its instruction burnt; what the two
        // instructions before it burnt and are declared at: the bench
        // asks for the leg's two token accounts again, and both are
        // there; what the transaction burnt as a caller sends it, and
        // the limit `dad-tx` declares for it.
        let ran = &swapped.ran;
        assert_eq!((ran.creations.len(), ran.created()), (2, 0), "{amount}");
        beside.push((
            amount,
            ran.leg.compute_units,
            ran.leg_units(),
            ran.creation_units().unwrap().iter().sum::<u64>(),
            ran.creations.iter().map(|c| c.units()).sum::<u32>(),
            ran.outcome.compute_units + 300,
            compute_limit(&[LegUnits::Walked(ran.leg.compute_units)], &ran.creations),
        ));
        let after = swapped.after.dynamic_fee.unwrap();
        // Inside the filter period: the references stay.
        assert_eq!(swapped.elapsed, 10);
        assert_eq!(after.tick_spacing_index_reference, 944);
        let (orders, _) = then.tick(ORDERS_BELOW);
        println!(
            "{}: {amount} down: {} out in {:?} turns, ends at tick {}, accumulator {}, {orders} \
             of the tick's orders left",
            lab.name,
            swapped.quoted.amount,
            swapped.quoted.walk_steps,
            swapped.after.tick_current,
            after.volatility_accumulator
        );
        seen.push((
            swapped.after.tick_current,
            swapped.quoted.walk_steps.unwrap(),
            after.volatility_accumulator,
            orders == 0,
        ));
    }
    // The tick the swap ends at, the module's turns, the accumulator the
    // program left, whether the tick's orders are gone. One turn reaches
    // the tick at the maximum; past it the groups are counted from the
    // reference again, one, two and three away.
    assert_eq!(
        seen,
        [
            (113_290, 1, 80_000, false),
            (113_280, 1, 80_000, false),
            (113_270, 2, 10_000, true),
            (113_200, 2, 10_000, true),
            (113_100, 3, 20_000, true),
            (112_980, 4, 30_000, true),
            (112_930, 4, 30_000, true),
        ]
    );
    // Every one of them is within the compute `dad-tx` declares for it,
    // as the bench sends it (each was held to that above). The bench
    // sends an instruction that creates each of the leg's token accounts
    // if it is missing, also for the two that are there, and `dad-tx`
    // counts them: here they burn 16,177 units together, and are declared
    // at 16,526. That is more than the fifth `dad-tx` adds to a leg of
    // one turn, 13,880; the first and the second of these swaps, whose
    // legs burnt 19,355 and 19,698 units less than they declared, are
    // within a limit that counted the leg alone, 83,283, by 16,608 and
    // 16,951 units: a leg of a pool with a dynamic fee declares 12,300 a
    // turn, and a leg of more turns the tick's orders it fills.
    println!("{}: beside the leg: {beside:#?}", lab.name);
    let one_turn: Vec<_> = beside
        .iter()
        .filter(|swap| swap.1 == 69_403)
        .cloned()
        .collect();
    assert_eq!(
        one_turn,
        [
            (
                48_540_511_390_046,
                69_403,
                50_048,
                16_177,
                16_526,
                66_675,
                Ok((103_114, Source::WalkSteps))
            ),
            (
                48_954_364_666_053,
                69_403,
                49_705,
                16_177,
                16_526,
                66_332,
                Ok((103_114, Source::WalkSteps))
            ),
        ]
    );
    for (amount, declared, _, burnt, _, with_the_leg, _) in &beside {
        // The same transactions against the limit of the leg alone: each
        // within it.
        let (alone, _) = compute_limit(&[LegUnits::Walked(*declared)], &[]).unwrap();
        assert_eq!(*burnt, 16_177, "{amount}");
        assert!(
            *with_the_leg <= u64::from(alone),
            "{amount}: {with_the_leg} against {alone}"
        );
    }
}

/// **Upward, a turn at the accumulator's maximum stops on a tick, and the
/// swap goes on.** Upward a tick is the lower edge of its group: a turn
/// that stops on it is still in the group below, and the groups are
/// counted from there.
///
/// The recorded pool has the tick for it, where its one position starts.
/// After fourteen swaps of the sequence a sale ends exactly on that
/// tick's price and crosses its liquidity out; ten seconds later, inside
/// the filter period and eight groups from the reference, which is the
/// accumulator's maximum to the group, a swap upward starts on the tick,
/// crosses it and goes on. Past the decay period the same swaps start
/// from a reference of zero and stop at every group.
///
/// And a turn of some length that stops on a tick: the pool after eleven
/// swaps, nine groups under its reference, with a tick of its position's
/// range written as one where liquidity starts and ends (a state the
/// test makes). The turn runs to it at the maximum, and from it the swap
/// goes on group by group.
#[test]
fn upward_at_the_maximum_a_turn_stops_on_a_tick_and_the_swap_goes_on() {
    let mut lab = Lab::new();
    let (base, quote_mint) = (lab.base, lab.quote);
    lab.play(14);
    lab.bench.advance(10);
    let sale = 52_882_071_171_178;
    lab.swap(base, sale, "down to where the position starts");
    let state = lab.state();
    assert!(lab.on_the_price_of(POSITION_STARTS), "on the tick's price");
    assert_eq!((state.tick_current, state.liquidity), (112_919, 0));
    lab.refused_by_both(base, 1, "down from the tick, nothing below");
    let mut seen = Vec::new();
    for wait in [10u32, 4_000] {
        let mut later = lab.clone();
        later.bench.advance(wait);
        let fee = later.fee();
        // Eight groups from the reference: the maximum, to the group.
        assert_eq!(
            (fee.tick_spacing_index_reference, fee.volatility_reference),
            (949, 0)
        );
        assert_eq!(
            949 - POSITION_STARTS.div_euclid(i32::from(state.tick_spacing)),
            8,
            "groups from the tick to the reference"
        );
        assert_eq!(fee.max_volatility_accumulator, 80_000);
        for amount in [
            1_000_000u64,
            1_000_000_000_000_000,
            200_000_000_000_000_000,
            700_000_000_000_000_000,
            2_000_000_000_000_000_000,
            5_000_000_000_000_000_000,
        ] {
            let mut then = later.clone();
            let swapped = then.swap(
                quote_mint,
                amount,
                &format!("up from the tick, {wait} s on"),
            );
            // Nothing in range when it starts; the position's liquidity
            // again once the tick is crossed.
            assert_eq!(swapped.before.liquidity, 0);
            assert_eq!(swapped.after.liquidity, 238_643_354_819_931_646);
            let after = swapped.after.dynamic_fee.unwrap();
            println!(
                "{}: {amount} up from the tick, {wait} s on: {} out in {:?} turns, ends at tick \
                 {}, accumulator {}",
                later.name,
                swapped.quoted.amount,
                swapped.quoted.walk_steps,
                swapped.after.tick_current,
                after.volatility_accumulator
            );
            seen.push((
                wait,
                swapped.after.tick_current,
                swapped.quoted.walk_steps.unwrap(),
                after.volatility_accumulator,
            ));
        }
    }
    // The seconds waited, the tick the swap ends at, the module's turns,
    // the accumulator the program left. Inside the filter period every
    // turn is at the maximum: one for the tick, one for all the rest.
    // Past the decay period the groups are counted from the tick's own,
    // and each is a turn.
    assert_eq!(
        seen,
        [
            (10, 112_920, 2, 80_000),
            (10, 112_920, 2, 80_000),
            (10, 112_973, 2, 80_000),
            (10, 113_105, 2, 80_000),
            (10, 113_445, 2, 80_000),
            (10, 114_209, 2, 80_000),
            (4_000, 112_920, 2, 10_000),
            (4_000, 112_920, 2, 10_000),
            (4_000, 112_976, 2, 10_000),
            (4_000, 113_116, 3, 20_000),
            (4_000, 113_462, 6, 50_000),
            (4_000, 114_225, 9, 80_000),
        ]
    );

    // A turn of some length that stops on a tick written in the range.
    let mut lab = Lab::new();
    lab.play(11);
    lab.bench.advance(30);
    let fee = lab.fee();
    assert_eq!(lab.state().tick_current, 113_315);
    assert_eq!(
        (fee.tick_spacing_index_reference, fee.volatility_accumulator),
        (953, fee.max_volatility_accumulator)
    );
    let written = 114_000;
    assert_eq!(lab.tick(written), (0, 0), "nothing on the tick before");
    lab.write_liquidity(written, 1_000, 0);
    let mut seen = Vec::new();
    for amount in [
        2_702_949_891_744_485_873u64,
        3_000_000_000_000_000_000,
        4_417_111_716_421_069_103,
    ] {
        let mut then = lab.clone();
        let swapped = then.swap(quote_mint, amount, "up, through the written tick");
        seen.push((
            swapped.after.tick_current,
            swapped.quoted.walk_steps.unwrap(),
            swapped.after.dynamic_fee.unwrap().volatility_accumulator,
        ));
    }
    println!("{}: through the written tick: {seen:?}", lab.name);
    // The tick the swap ends at, the module's turns, the accumulator the
    // program left. The first ends ten ticks past the written one: the
    // program counts three groups from the reference there, the tick's
    // own group below it and one step up. The last is the sequence's
    // twelfth swap, which without the written tick is one turn: with it,
    // five, back to the reference's own group.
    assert_eq!(
        seen,
        [(114_010, 2, 30_000), (114_087, 2, 30_000), (114_460, 5, 0)]
    );
}

/// **A tick's limit orders are filled as the program fills them.** The
/// recorded pool stands on the price of a tick with orders left: a swap
/// upward fills them at once, the fee on its input.
///
/// - What the fee leaves of an input buys the orders at the tick's price:
///   inputs an atom apart, around the one where the fee's rounding moves
///   the output.
/// - The inputs that buy the orders whole, from the least to the most:
///   each takes them all, and all of itself. One atom more is refused,
///   by both: nothing is left above the tick.
/// - A tick with orders and liquidity, reached from above, where the fee
///   is taken from the output: the liquidity is crossed once the orders
///   are gone, and not while one is left. The recorded tick has orders
///   and no liquidity; the liquidity is written (a state the test makes).
#[test]
fn a_ticks_orders_are_filled_as_the_program_fills_them() {
    let lab = Lab::new();
    let (base, quote_mint) = (lab.base, lab.quote);
    assert!(
        lab.on_the_price_of(ORDERS_ABOVE),
        "recorded on a tick's price"
    );
    assert_eq!(lab.tick(ORDERS_ABOVE).0, 8_247);
    let mut paid = Vec::new();
    for amount in [100_026_144u64, 100_026_145, 100_127_284, 100_228_422] {
        let mut then = lab.clone();
        let swapped = then.swap(quote_mint, amount, "into the orders");
        assert_eq!(then.tick(ORDERS_ABOVE).0, 8_247 - swapped.quoted.amount);
        paid.push(swapped.quoted.amount);
    }
    assert_eq!(paid, [988, 988, 989, 990]);
    // The orders whole: the least input that buys them, and the most the
    // pool takes.
    let (least, most) = (834_090_619u64, 834_191_757u64);
    let mut then = lab.clone();
    let short = then.swap(quote_mint, least - 1, "an atom short of the orders");
    assert_eq!((short.quoted.amount, then.tick(ORDERS_ABOVE).0), (8_246, 1));
    for amount in [least, least + 1_138, most - 1, most] {
        let mut then = lab.clone();
        let swapped = then.swap(quote_mint, amount, "the orders whole");
        assert_eq!(swapped.quoted.amount, 8_247, "{amount}");
        // The orders are gone, and with them the liquidity that ends on
        // the tick.
        assert_eq!(then.tick(ORDERS_ABOVE).0, 0, "{amount}");
        assert_eq!(swapped.after.liquidity, 0, "{amount}");
    }
    lab.refused_by_both(quote_mint, most + 1, "an atom more than the orders take");

    // Orders and liquidity on one tick, the fee on the output.
    let mut lab = Lab::new();
    let (orders, liquidity_on_it) = lab.tick(ORDERS_FIRST_DOWN);
    assert_eq!((orders, liquidity_on_it), (49_031_800_664_317_426, 0));
    let in_range = lab.state().liquidity;
    let half = in_range / 2;
    lab.write_liquidity(ORDERS_FIRST_DOWN, half, half as i128);
    let mut seen = Vec::new();
    for amount in [
        4_670_281_621_219u64,
        5_000_000_000_000,
        6_000_000_000_000,
        12_000_000_000_000,
    ] {
        let mut then = lab.clone();
        let swapped = then.swap(base, amount, "down, through orders and liquidity");
        let (left, _) = then.tick(ORDERS_FIRST_DOWN);
        seen.push((
            swapped.after.tick_current,
            left == 0,
            swapped.after.liquidity == in_range - half,
        ));
        // The liquidity in range changes exactly when the orders are gone.
        assert_eq!(
            swapped.after.liquidity,
            if left == 0 { in_range - half } else { in_range },
            "{amount}: {left} of the orders left"
        );
    }
    // The tick the swap ends at, whether the orders are gone, whether the
    // liquidity was crossed: two sales end in the orders, two go on with
    // half the liquidity.
    assert_eq!(
        seen,
        [
            (114_720, false, false),
            (114_720, false, false),
            (114_674, true, true),
            (114_365, true, true),
        ]
    );
}

/// **Another wallet pays**: the fee and the token account the swap
/// creates are the payer's, the swap's amounts the trader's, and the two
/// of them are the only signers.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let what = format!("{name}: {input}, another wallet paying");
                let amount = 10_000_000;
                let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let mut bench = fresh.clone();
                bench.payer = wallet(1);
                let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                req.walk_steps = quoted.walk_steps;
                assert_ne!(req.payer, req.trader);
                one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
                    .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                the_fee_is_the_programs(
                    &what,
                    &bench,
                    &*pool,
                    &input,
                    &counted(&fresh, &pool.key()),
                    &quoted,
                    &ran,
                );
                assert_eq!(ran.outcome.signers, [bench.payer, bench.trader], "{what}");
                assert_eq!(ran.outcome.lamport_delta(&bench.trader), 0, "{what}");
                assert_eq!(
                    ran.outcome.token_delta(&ran.leg.destination),
                    i128::from(quoted.amount),
                    "{what}: received against the quote"
                );
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 9, "swaps another wallet paid for");
}

/// **The programs of the cases are the builds the module says it was
/// proved against, and the module names no other**; and their images on
/// chain are as long as the module and `dad-tx` declare them: a caller
/// declares the bytes a transaction loads from those numbers.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    // The builds of the venue's program the cases ran.
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in recorded(CASES) {
        let venue = case
            .programs
            .get(&info.program)
            .unwrap_or_else(|| panic!("{name}: the venue's program is not in the case"));
        cases_ran.insert((info.program, venue.sha256, venue.deployed_slot));
        // A build deployed after the accounts were read is not the one
        // the chain ran on them.
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
        }
        assert!(
            info.proved.iter().any(|build| build.program == info.program
                && build.sha256 == venue.sha256
                && build.deployed_slot == venue.deployed_slot),
            "{name}: {} deployed at {} with SHA-256 {} is not in the module's `proved`",
            info.program,
            venue.deployed_slot,
            venue.sha256_hex()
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
    assert_eq!(images, 25, "images held to the chain's");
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

/// The token accounts of `mint` the case holds: every one under
/// Token-2022 whose first bytes name it, and not the mint itself.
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
/// accounts to carry: the pause's.
fn extend(bench: &mut Bench, case: &Case, mint: &Address, kind: u16, value: &[u8]) {
    add_extension(bench, mint, kind, value);
    if kind == 26 {
        for key in accounts_of(case, mint) {
            add_extension(bench, &key, 27, &[]);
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

/// Writes the rates of the transfer fee of `mint`, both schedules, capped
/// at `maximum`.
fn rate_of(bench: &mut Bench, mint: &Address, maximum: u64, bps: u16) {
    let mut account = bench.account(mint).unwrap();
    let d = &mut account.data;
    let mut at = 166;
    while at + 4 <= d.len() {
        let kind = u16::from_le_bytes([d[at], d[at + 1]]);
        let len = usize::from(u16::from_le_bytes([d[at + 2], d[at + 3]]));
        if kind == 1 {
            for schedule in [at + 4 + 72, at + 4 + 90] {
                d[schedule + 8..schedule + 16].copy_from_slice(&maximum.to_le_bytes());
                d[schedule + 16..schedule + 18].copy_from_slice(&bps.to_le_bytes());
            }
            break;
        }
        at += 4 + len;
    }
    bench.svm.set_account(*mint, account).unwrap();
}

/// Extensions a transfer does not look for and that oblige nothing of
/// an account: a close authority, a scaled amount, interest, the two of
/// confidential transfers, a group pointer.
const OTHERS: [(u16, usize); 6] = [(3, 32), (25, 56), (10, 52), (4, 65), (16, 129), (20, 64)];

/// What the recorded mint under Token-2022 is written with, by name:
/// each is a state the module quotes, and the program trades as it does
/// the mint as it is. The mint carries a fee, a permanent delegate and a
/// hook already, the fee third of eight extensions.
const WRITTEN: [&str; 11] = [
    "one extension more",
    "three more",
    "six more",
    "three more, before its own",
    "a pause, off",
    "its fee capped at nothing",
    "two bytes after its extensions",
    "eight bytes after its extensions",
    "5,000 bytes after its extensions",
    "bytes after its extensions, to a byte short of a multiple of 250",
    "bytes after its extensions, to a multiple of 250",
];

/// Writes `what` of [`WRITTEN`] on `mint`.
fn write_on(bench: &mut Bench, case: &Case, mint: &Address, what: &str) {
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
        "a pause, off" => extend(bench, case, mint, 26, &[0; 33]),
        // A rate that takes nothing: no atom, at the most.
        "its fee capped at nothing" => rate_of(bench, mint, 0, 100),
        "two bytes after its extensions" => pad(bench, mint, 2),
        "eight bytes after its extensions" => pad(bench, mint, 8),
        "5,000 bytes after its extensions" => pad(bench, mint, 5_000),
        "bytes after its extensions, to a byte short of a multiple of 250" => {
            pad_to_250s(bench, mint, true)
        }
        "bytes after its extensions, to a multiple of 250" => pad_to_250s(bench, mint, false),
        other => panic!("{other}"),
    }
}

/// **A leg declares what its swap burns, by the mints it moves.** Under
/// Token-2022 a transfer burns by the extensions its mint carries, and
/// the program itself looks through each such mint for a transfer fee,
/// once for the input and for the output of a swap that pins its input
/// and twice for the output of one that pins its output: a leg counts
/// both from the two mints, as the pool read them when it was opened.
///
/// On the recorded pool with a mint under Token-2022, which carries a fee
/// that takes nothing third of its eight extensions, a permanent delegate
/// and a hook with no program, the mint is written with more: extensions
/// a transfer does not look for, after its own and before them; a pause
/// that is off; its fee made to name a rate and capped at nothing; and
/// bytes after the last extension, two, eight and five thousand, and to a
/// length that is a multiple of 250 and to one byte short of it. On each
/// state a swap each way at three sizes, with the input pinned and with
/// the output pinned where the module prices it: every swap is held to
/// what a swap is held to, its leg declares no less than it burnt, and
/// each transfer burnt no more than its mint's number.
///
/// And the same swap on the pool as it is, which moves the same amounts
/// over the same turns: a swap burns over it what its leg declares over
/// that swap's, to the unit, but where the fee is made to name a rate,
/// declared at the most its computing burns, which is pinned; the look
/// finds the fee before it reaches what follows the last extension. And
/// the least a swap on the pool as it is came under its number.
#[test]
fn a_leg_declares_what_its_swap_burns_by_its_mints() {
    use std::collections::{BTreeMap, BTreeSet};
    const SIZES: [u64; 3] = [1_000, 1_000_000, 100_000_000];
    let (name, case, fresh) = recorded("raydium-clmm-token-2022").remove(0);
    let pool = pools(&case, &fresh).remove(0);
    let pair = pool.pair();
    let mint = [pair.base, pair.quote]
        .into_iter()
        .find(|side| side.token_program == TOKEN_2022_PROGRAM)
        .expect("a mint under Token-2022")
        .mint;
    // A swap, held, and what its leg declared and its swap burnt.
    let declared_and_burnt =
        |what: &str, before: &Bench, input: &Address, amount: u64, mode: Mode| {
            let pool = pools(&case, before).remove(0);
            let pays = quote(before, &*pool, input, amount, Mode::ExactIn, Walk::WIDEST).ok()?;
            let asked = match mode {
                Mode::ExactIn => amount,
                Mode::ExactOut => pays.amount,
            };
            let quoted = quote(before, &*pool, input, asked, mode, Walk::WIDEST).ok()?;
            let amounts = match mode {
                Mode::ExactIn => (asked, quoted.amount),
                Mode::ExactOut => (quoted.amount, asked),
            };
            // The trader's two token accounts are there before the swap:
            // what creating them burns on a mint written with more is
            // `dad-tx`'s, and none of the leg's.
            let mut bench = before.clone();
            let trader = bench.trader;
            for side in [pair.base, pair.quote] {
                bench
                    .fund(&trader, &side.mint, &side.token_program, 0)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
            }
            let mut req = request(&bench, &*pool, input, amounts.0, amounts.1, mode);
            req.walk_steps = quoted.walk_steps;
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, amounts)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            Some((ran.leg.compute_units, ran.leg_units(), quoted.walk_steps))
        };
    let (mut swaps, mut to_the_unit) = (0u32, 0u32);
    let mut apart: BTreeMap<&str, BTreeSet<i64>> = BTreeMap::new();
    // The least a swap on the pool as it is came under its number.
    let mut least = i64::MAX;
    for what in WRITTEN {
        let mut bench = fresh.clone();
        write_on(&mut bench, &case, &mint, what);
        for input in [pair.base.mint, pair.quote.mint] {
            for size in SIZES {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let on = format!("{name}: {what}: {size} of {input}, {mode:?}");
                    let plain = declared_and_burnt(&on, &fresh, &input, size, mode);
                    let written = declared_and_burnt(&on, &bench, &input, size, mode);
                    let (Some(plain), Some(written)) = (plain, written) else {
                        assert_eq!(
                            (plain.is_some(), written.is_some()),
                            (false, false),
                            "{on}: priced on one and not the other"
                        );
                        continue;
                    };
                    assert_eq!(plain.2, written.2, "{on}: the turns");
                    swaps += 1;
                    let under = |(declared, burnt, _): (u32, u64, Option<u16>)| {
                        i64::from(declared) - burnt as i64
                    };
                    least = least.min(under(plain));
                    let more = under(written) - under(plain);
                    if more == 0 {
                        to_the_unit += 1;
                    } else {
                        apart.entry(what).or_default().insert(more);
                    }
                }
            }
        }
    }
    println!(
        "{swaps} swaps, {to_the_unit} to the unit; the least under on the pool as it is {least}"
    );
    for (what, more) in &apart {
        println!("{what}: {more:?}");
    }
    assert_eq!((swaps, to_the_unit, least), (132, 108, 13_373));
    let apart: Vec<(&str, Vec<i64>)> = apart
        .into_iter()
        .map(|(what, more)| (what, more.into_iter().collect()))
        .collect();
    // A fee that names a rate is declared at what its computing burns at
    // the most, 935 units a look: some hundreds over what it burns on a
    // swap that pins its input, and on the second look through the
    // output of one that pins it.
    // The six more carry two extensions that let the mint's accounts take
    // a confidential state or confidential fees: the leg declares the
    // trader's account of the mint 125 units dearer for each, which as
    // made burns nothing more.
    assert_eq!(
        apart,
        [
            ("its fee capped at nothing", vec![249, 725]),
            ("six more", vec![250])
        ]
    );
}

/// **Moves `mint`, a mint of the token program, to Token-2022**, and
/// every token account of it the case holds: the bytes as they are, which
/// Token-2022 reads as a mint and as accounts of no extension.
fn to_token_2022(bench: &mut Bench, case: &Case, mint: &Address) {
    for (key, recorded) in &case.accounts {
        let of_the_mint =
            *key == *mint || (recorded.data.len() == 165 && recorded.data[..32] == mint.to_bytes());
        if of_the_mint && recorded.owner == TOKEN_PROGRAM {
            let mut account = bench.account(key).unwrap();
            account.owner = TOKEN_2022_PROGRAM;
            bench.svm.set_account(*key, account).unwrap();
        }
    }
}

/// What a mint of the token program is written as under Token-2022.
const MOVED: [&str; 5] = [
    "of no extension",
    "with room for extensions and none",
    "with one extension",
    "with one extension and two bytes after it",
    "with one extension and eight bytes after it",
];

/// **A mint under Token-2022 that carries no fee is declared by its
/// bytes too**: the program's looks through a mint of no extension, and
/// through one with bytes for extensions, before it goes past any. On
/// every recorded pool, the mint of the token program that is not wrapped
/// SOL is written as a mint of Token-2022, with its accounts: of no
/// extension, with room for extensions and none, with one extension that
/// a transfer does not look for, and with bytes after it. On each, a swap
/// each way of a pool's one turn, with the input pinned and with the
/// output pinned where the module prices it, held to what a swap is held
/// to, and set beside the same swap on the pool as it is: by what the
/// mint is written as, how much more or less it comes under its number is
/// pinned. A second look through the output's mint, where the swap pins
/// it, burns less than the first, which a leg declares it at; and the
/// pool's vaults, of no extension, make each transfer cheaper than
/// between associated accounts.
#[test]
fn a_mint_moved_to_token_2022_is_declared_by_its_bytes() {
    use std::collections::{BTreeMap, BTreeSet};
    let mut swaps = 0u32;
    let mut apart: BTreeMap<&str, BTreeSet<i64>> = BTreeMap::new();
    for (name, case, fresh) in recorded(CASES) {
        let pool = pools(&case, &fresh).remove(0);
        let pair = pool.pair();
        let Some(moved) = [pair.base, pair.quote].into_iter().find(|side| {
            side.token_program == TOKEN_PROGRAM && side.mint != dad_token::address::WRAPPED_SOL_MINT
        }) else {
            continue;
        };
        let mint = moved.mint;
        let declared_and_burnt =
            |what: &str, before: &Bench, input: &Address, amount: u64, mode: Mode| {
                let pool = pools(&case, before).remove(0);
                let quoted = quote(before, &*pool, input, amount, mode, Walk::WIDEST).ok()?;
                let amounts = match mode {
                    Mode::ExactIn => (amount, quoted.amount),
                    Mode::ExactOut => (quoted.amount, amount),
                };
                let mut bench = before.clone();
                let mut req = request(&bench, &*pool, input, amounts.0, amounts.1, mode);
                req.walk_steps = quoted.walk_steps;
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                holds(&bench, &case, &*pool, &req, &ran, amounts)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                Some((ran.leg.compute_units, ran.leg_units()))
            };
        for what in MOVED {
            let mut bench = fresh.clone();
            to_token_2022(&mut bench, &case, &mint);
            match what {
                "of no extension" => {}
                "with room for extensions and none" => {
                    let mut account = bench.account(&mint).unwrap();
                    account.data.resize(165, 0);
                    account.data.push(1);
                    account.lamports = account.lamports.max(10_000_000);
                    bench.svm.set_account(mint, account).unwrap();
                }
                _ => {
                    add_extension(&mut bench, &mint, 3, &[0; 32]);
                    if what.ends_with("two bytes after it") {
                        pad(&mut bench, &mint, 2);
                    } else if what.ends_with("eight bytes after it") {
                        pad(&mut bench, &mint, 8);
                    }
                }
            }
            for input in [pair.base.mint, pair.quote.mint] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let on = format!("{name}: {mint} {what}: {input}, {mode:?}");
                    let size = 1_000;
                    let plain = declared_and_burnt(&on, &fresh, &input, size, mode);
                    let written = declared_and_burnt(&on, &bench, &input, size, mode);
                    let (Some(plain), Some(written)) = (plain, written) else {
                        assert_eq!(
                            (plain.is_some(), written.is_some()),
                            (false, false),
                            "{on}: priced on one and not the other"
                        );
                        continue;
                    };
                    swaps += 1;
                    let under = |(declared, burnt): (u32, u64)| i64::from(declared) - burnt as i64;
                    apart
                        .entry(what)
                        .or_default()
                        .insert(under(written) - under(plain));
                }
            }
        }
    }
    println!("{swaps} swaps");
    for (what, more) in &apart {
        println!("{what}: {more:?}");
    }
    assert_eq!(swaps, 75);
    let apart: Vec<(&str, Vec<i64>)> = apart
        .into_iter()
        .map(|(what, more)| (what, more.into_iter().collect()))
        .collect();
    // The transfer of the moved mint from or to a vault of no extension
    // burns 120 units under its number, and the look through it a few
    // under what it is declared at; the second look through the output of
    // a swap that pins it some 80 to 180 under the first's number; two
    // bytes after the last extension end each look 12 sooner than four.
    // And the leg declares the trader's account of the mint at its
    // costliest, which as made burns nothing more: 269 units more to it
    // under Token-2022, 327 more from it (334, against 7 under SPL
    // Token).
    assert_eq!(
        apart,
        [
            ("of no extension", vec![389, 403, 451, 465, 469]),
            ("with one extension", vec![389, 403, 451, 465, 564]),
            (
                "with one extension and eight bytes after it",
                vec![389, 403, 451, 465, 564]
            ),
            (
                "with one extension and two bytes after it",
                vec![401, 415, 463, 477, 588]
            ),
            (
                "with room for extensions and none",
                vec![391, 405, 453, 467, 568]
            ),
        ]
    );
}

/// **Writes `n` of the pool's rewards open and emitting**, from the first:
/// opened 400 days before the clock, ending 400 days after it, brought up
/// to the clock a year before it, 2^103 − 1 a second over 2^64 (Q64.64):
/// the costliest a swap brings up to the clock in the search the
/// module's number was set by.
fn rewards_open(bench: &mut Bench, key: &Address, n: usize) {
    let now = bench.clock().unix_timestamp as u64;
    for i in 0..n {
        reward_at(
            bench,
            key,
            i,
            (
                2,
                now - 400 * 86_400,
                now + 400 * 86_400,
                now - 365 * 86_400,
            ),
            (1 << 103) - 1,
        );
    }
}

/// Writes reward `index` of the pool at `key`: its state, when it opens,
/// ends and was last brought up, and what it emits a second (Q64.64);
/// its mint, vault and authority keys of the reward's own, and a growth.
fn reward_at(
    bench: &mut Bench,
    key: &Address,
    index: usize,
    (state, open, end, last): (u8, u64, u64, u64),
    emits: u128,
) {
    let mut account = bench.account(key).unwrap();
    let d = &mut account.data;
    let at = PoolState::REWARDS_AT + 169 * index;
    d[at] = state;
    d[at + 1..at + 9].copy_from_slice(&open.to_le_bytes());
    d[at + 9..at + 17].copy_from_slice(&end.to_le_bytes());
    d[at + 17..at + 25].copy_from_slice(&last.to_le_bytes());
    d[at + 25..at + 41].copy_from_slice(&emits.to_le_bytes());
    d[at + 41..at + 57].fill(0);
    d[at + 57..at + 89].copy_from_slice(&[0x31 + index as u8; 32]);
    d[at + 89..at + 121].copy_from_slice(&[0x41 + index as u8; 32]);
    d[at + 121..at + 153].copy_from_slice(&[0x51 + index as u8; 32]);
    d[at + 153..at + 169].copy_from_slice(&(1u128 << 73).to_le_bytes());
    bench.svm.set_account(*key, account).unwrap();
}

/// What a swap's leg declared, what it burnt and its turns: the swap of
/// `asked` with the input or the output pinned, built from the quote and
/// held to all a swap is held to. `None` where the module prices none.
fn held_swap(
    what: &str,
    case: &Case,
    before: &Bench,
    pool: &dyn Pool,
    input: &Address,
    asked: u64,
    mode: Mode,
) -> Option<(u32, u64, u16)> {
    let quoted = quote(before, pool, input, asked, mode, Walk::WIDEST).ok()?;
    // A walk of more turns than a transaction has compute for is the far
    // end's proof's, not these.
    if quoted.walk_steps? > 60 {
        return None;
    }
    let (amount_in, amount_out) = amounts(mode, asked, quoted.amount);
    let mut bench = before.clone();
    let mut req = request(&bench, pool, input, amount_in, amount_out, mode);
    req.walk_steps = quoted.walk_steps;
    let ran = swap(&mut bench, pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    holds(&bench, case, pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    Some((ran.leg.compute_units, ran.leg_units(), quoted.walk_steps?))
}

/// **What the trader's two accounts at their costliest are declared at
/// by a leg on `pool`** that takes `input`: the transfer from the
/// trader's, the call that clears its delegate, and the one to the
/// recipient's ([`compute::own_units`]), and what the program reads more
/// of the two ([`compute::OWN_READ_UNITS`]).
fn wallets_declared(bench: &Bench, pool: &dyn Pool, input: &Address) -> u32 {
    let pair = pool.pair();
    let (gives, receives) = if *input == pair.base.mint {
        (pair.base, pair.quote)
    } else {
        (pair.quote, pair.base)
    };
    let own = |side: &dad_venue::Side, from: bool| {
        let mint = bench.account(&side.mint).unwrap();
        compute::own_units(&mint.data, &side.token_program, from).unwrap()
    };
    own(&gives, true)
        + compute::cleared_units(&gives.token_program)
        + own(&receives, false)
        + 2 * compute::OWN_READ_UNITS
}

/// [`held_swap`] with the trader's two accounts made and left at their
/// costliest before it ([`Bench::costliest_own`]), the one it takes from
/// allowed exactly what it takes: held to all a swap is held to but its
/// transfers' numbers, which such accounts make it burn past. What its
/// leg declared and what it burnt.
fn held_swap_at_the_costliest(
    what: &str,
    case: &Case,
    before: &Bench,
    pool: &dyn Pool,
    input: &Address,
    asked: u64,
    mode: Mode,
) -> (u32, u64) {
    let quoted = quote(before, pool, input, asked, mode, Walk::WIDEST).unwrap();
    let (amount_in, amount_out) = amounts(mode, asked, quoted.amount);
    let mut bench = before.clone();
    let mut req = request(&bench, pool, input, amount_in, amount_out, mode);
    req.walk_steps = quoted.walk_steps;
    let side = pool.pair().side(input).unwrap();
    let trader = bench.trader;
    bench
        .fund(&trader, &side.mint, &side.token_program, req.max_in())
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let leg = pool
        .leg(&req, &bench.chain(), &bench.clock())
        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
    bench
        .create_token_accounts(&leg)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    bench
        .costliest_own(&leg, amount_in)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let ran = swap(&mut bench, pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    proof::holds(&bench, case, pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    (ran.leg.compute_units, ran.leg_units())
}

/// The amounts of a walk at the edge: the largest input the pool takes,
/// an atom under it, and a quarter, a half and three quarters of it.
fn edge_amounts(bench: &Bench, pool: &dyn Pool, input: &Address) -> Vec<u64> {
    let takes =
        |amount: u64| quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST).is_ok();
    let (mut most, mut none) = (1_000u64, 4_000_000_000_000_000u64);
    assert!(takes(most));
    while none - most > 1 {
        let middle = most + (none - most) / 2;
        if takes(middle) {
            most = middle;
        } else {
            none = middle;
        }
    }
    let parts = [6u64, 12, 18].map(|part| (u128::from(most) * u128::from(part) / 24) as u64);
    [most, most - 1].into_iter().chain(parts).collect()
}

/// The state of the proof that set the fixed part
/// ([`a_swap_that_empties_an_array_of_the_extensions_writes_the_extension`]):
/// at the edge of the pool's own bitmap, a tick of orders at the
/// twenty-sixth place of the first array the extension names.
fn orders_at_the_edge(case: &Case, fresh: &Bench, key: &Address, up: bool) -> Bench {
    let state = PoolState::decode(&fresh.account(key).unwrap().data).unwrap();
    let (mut bench, arrays) = at_the_edge_of_its_bitmap(case, fresh, key, up, 1_000_000_000);
    let mut account = bench.account(&arrays[1]).unwrap();
    let start = i32::from_le_bytes(account.data[40..44].try_into().unwrap());
    account.data[TICKS_AT..INITIALIZED_TICKS_AT].fill(0);
    let mut tick = a_recorded_tick_of_orders("raydium-clmm-token-2022");
    tick[..4].copy_from_slice(&(start + 25 * i32::from(state.tick_spacing)).to_le_bytes());
    account.data[TICKS_AT + 25 * TICK_LEN..][..TICK_LEN].copy_from_slice(&tick);
    account.data[INITIALIZED_TICKS_AT] = 1;
    bench.svm.set_account(arrays[1], account).unwrap();
    bench
}

/// **A leg declares the rewards its swap brings up to the clock.** At
/// every swap the program brings each of the pool's rewards that is
/// initialized and not at its end up to the clock, and carries the
/// growth of each initialized one over every tick it crosses. No
/// recorded pool has a reward open: they are written, one and three, at
/// the costliest the search found (2^103 − 1 a second, a year since they
/// were last brought up), and three ended, and three not open yet. On
/// the dense pool and on the pool under Token-2022: the ladder each way,
/// with the input pinned and with the output pinned, on the pool as
/// recorded; and the state that set the fixed part before, the edge of
/// the pool's own bitmap with orders in the extension's first array, up
/// and down, at the largest input the pool takes and parts of it. Every
/// swap is held to what a swap is held to, its leg declares no less than
/// it burnt, and declares over the same swap of the pool as it is 3,416
/// units for each reward it may bring up and 3 a turn for each
/// initialized reward more. Where the pool's liquidity takes more than
/// 64 bits a reward burns the most
/// (`the_swap_that_set_each_number_comes_a_hundred_under_it`). The least a swap came under its number is
/// pinned, by pool and by what the rewards are.
#[test]
fn a_leg_declares_the_rewards_its_swap_brings_up_to_the_clock() {
    use std::collections::BTreeMap;
    const MOST_TICK: i32 = 443_636;
    let mut least: BTreeMap<(String, &str, &str), i64> = BTreeMap::new();
    let mut swaps = 0u32;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            if 516 * state.array_span() > MOST_TICK {
                continue;
            }
            let now = fresh.clock().unix_timestamp as u64;
            let mut bases: Vec<(&str, Bench)> = vec![("as recorded", fresh.clone())];
            for up in [true, false] {
                let label = if up {
                    "at the edge, up"
                } else {
                    "at the edge, down"
                };
                bases.push((label, orders_at_the_edge(&case, &fresh, &key, up)));
            }
            for (base, before) in &bases {
                let plain = MODULE
                    .open(&Candidate::account(key), &before.chain())
                    .unwrap();
                let pair = plain.pair();
                let initialized = |bench: &Bench| {
                    PoolState::rewards(&bench.account(&key).unwrap().data)
                        .unwrap()
                        .iter()
                        .filter(|reward| reward.is_initialized())
                        .count() as u32
                };
                let mut variants: Vec<(&str, u32, Bench)> = Vec::new();
                for (label, n) in [("one open", 1u32), ("three open", 3)] {
                    let mut bench = before.clone();
                    rewards_open(&mut bench, &key, n as usize);
                    variants.push((label, n, bench));
                }
                let mut ended = before.clone();
                let mut later = before.clone();
                for i in 0..3 {
                    let day = 86_400;
                    reward_at(
                        &mut ended,
                        &key,
                        i,
                        (3, now - 400 * day, now - day, now - day),
                        1 << 74,
                    );
                    reward_at(
                        &mut later,
                        &key,
                        i,
                        (1, now + day, now + 400 * day, now + day),
                        1 << 74,
                    );
                }
                variants.push(("three ended", 0, ended));
                variants.push(("three not open yet", 3, later));
                for input in [pair.base.mint, pair.quote.mint] {
                    if base.contains("up") && input != pair.quote.mint
                        || base.contains("down") && input != pair.base.mint
                    {
                        continue;
                    }
                    let sizes = if *base == "as recorded" {
                        LADDER.to_vec()
                    } else {
                        edge_amounts(before, &*plain, &input)
                    };
                    for size in sizes {
                        for mode in [Mode::ExactIn, Mode::ExactOut] {
                            let asked = match mode {
                                Mode::ExactIn => size,
                                Mode::ExactOut => match quote(
                                    before,
                                    &*plain,
                                    &input,
                                    size,
                                    Mode::ExactIn,
                                    Walk::WIDEST,
                                ) {
                                    Ok(quoted) => quoted.amount,
                                    Err(_) => continue,
                                },
                            };
                            let what = format!("{name}, {base}: {asked} of {input}, {mode:?}");
                            let Some((plain_declared, _, _)) =
                                held_swap(&what, &case, before, &*plain, &input, asked, mode)
                            else {
                                continue;
                            };
                            if plain_declared > COMPUTE_UNITS_MOST {
                                continue;
                            }
                            for (label, open, bench) in &variants {
                                let what = format!("{what}, rewards {label}");
                                let pool = MODULE
                                    .open(&Candidate::account(key), &bench.chain())
                                    .unwrap();
                                let (declared, burnt, turns) =
                                    held_swap(&what, &case, bench, &*pool, &input, asked, mode)
                                        .unwrap_or_else(|| panic!("{what}: no quote"));
                                let more_initialized = initialized(bench) - initialized(before);
                                assert_eq!(
                                    declared,
                                    plain_declared
                                        + open * 3_416
                                        + more_initialized * 3 * u32::from(turns),
                                    "{what}"
                                );
                                swaps += 1;
                                let under = i64::from(declared) - burnt as i64;
                                let entry =
                                    least.entry((name.clone(), base, label)).or_insert(i64::MAX);
                                *entry = (*entry).min(under);
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{swaps} swaps");
    for (which, under) in &least {
        println!("{which:?}: {under}");
    }
    assert_eq!(swaps, 312);
    // By pool, state and rewards, the least a swap came under its number:
    // a reward ended or not open yet is brought up to next to nothing,
    // and one open costs some hundreds of units under what is declared
    // for it, which is set where the pool's liquidity takes more than 64
    // bits.
    assert_eq!(
        least.into_iter().collect::<Vec<_>>(),
        [
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "as recorded",
                    "one open"
                ),
                3_462
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "as recorded",
                    "three ended"
                ),
                2_780
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "as recorded",
                    "three not open yet"
                ),
                13_052
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "as recorded",
                    "three open"
                ),
                4_790
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "at the edge, down",
                    "one open"
                ),
                13_085
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "at the edge, down",
                    "three ended"
                ),
                11_972
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "at the edge, down",
                    "three not open yet"
                ),
                22_244
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "at the edge, down",
                    "three open"
                ),
                15_293
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "at the edge, up",
                    "one open"
                ),
                16_544
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "at the edge, up",
                    "three ended"
                ),
                15_431
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "at the edge, up",
                    "three not open yet"
                ),
                25_703
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    "at the edge, up",
                    "three open"
                ),
                18_752
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "as recorded",
                    "one open"
                ),
                14_053
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "as recorded",
                    "three ended"
                ),
                13_364
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "as recorded",
                    "three not open yet"
                ),
                23_636
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "as recorded",
                    "three open"
                ),
                15_395
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "at the edge, down",
                    "one open"
                ),
                13_789
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "at the edge, down",
                    "three ended"
                ),
                12_676
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "at the edge, down",
                    "three not open yet"
                ),
                22_948
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "at the edge, down",
                    "three open"
                ),
                15_997
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "at the edge, up",
                    "one open"
                ),
                17_186
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "at the edge, up",
                    "three ended"
                ),
                16_073
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "at the edge, up",
                    "three not open yet"
                ),
                26_345
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    "at the edge, up",
                    "three open"
                ),
                19_394
            ),
        ]
    );
}

/// **A walk far into the bitmap extension declares what finding its
/// arrays burns, both ways.** Past the pool's own bitmap the program
/// reads the extension's bitmap a word of 512 arrays at a time to find
/// the next array of a walk, on the side the walk starts on toward the
/// pool's own bitmap, through it, and outward on the other side. Written
/// ([`a_written_walk`]), on the dense pool and on the pool under
/// Token-2022, upward and mirrored downward: a walk of three arrays, a
/// tick ahead of the price in the first, a tick in the second on which a
/// position of half the pool's liquidity ends, a tick in the third;
/// from the edge of the pool's own bitmap out (its third array at 514,
/// 6,000 and 7,000), from inside it out (0 to 7,000, 509 to 512), from
/// the far end of one side in (−7,001 to −600, and on to 100 in the
/// pool's own bitmap), and from one side across to the other (−7,001 to
/// 7,000). At the largest input the pool takes and parts of it, with the
/// input pinned and with the output pinned: every swap is held to what a
/// swap is held to, and its leg declares no less than it burnt. By pool
/// and layout, the least a swap came under its number is pinned.
#[test]
fn a_walk_far_into_the_extension_declares_what_finding_its_arrays_burns() {
    use std::collections::BTreeMap;
    const LIQUIDITY: u128 = 1_000_000_000;
    let ends = Written::Ends(LIQUIDITY / 2);
    let unit = Written::Unit;
    let layouts: [[i32; 3]; 9] = [
        [511, 512, 514],
        [511, 512, 6_000],
        [511, 512, 7_000],
        [0, 7_000, 7_002],
        [509, 512, 514],
        [-7_001, -600, -598],
        [-7_001, 100, 102],
        [-7_001, 7_000, 7_002],
        [-600, 100, 102],
    ];
    let mut least: BTreeMap<(String, bool, [i32; 3]), i64> = BTreeMap::new();
    let mut swaps = 0u32;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            if state.tick_spacing != 1 {
                continue;
            }
            for up in [true, false] {
                for layout in layouts {
                    // Downward, the arrays mirrored about the middle of
                    // the pool's own bitmap.
                    let arrays = layout.map(|index| if up { index } else { -index - 1 });
                    let (first, last) = if up { (30, 20) } else { (20, 30) };
                    let bench = a_written_walk(
                        &case,
                        &fresh,
                        &key,
                        LIQUIDITY,
                        up,
                        &[
                            (arrays[0], &[(first, unit)]),
                            (arrays[1], &[(25, ends)]),
                            (arrays[2], &[(last, unit)]),
                        ],
                    );
                    let what = format!("{name}: {arrays:?}");
                    for (_, _, declared, burnt, _) in written_swaps(&what, &case, &bench, &key, up)
                    {
                        swaps += 1;
                        let under = i64::from(declared) - burnt as i64;
                        let entry = least.entry((name.clone(), up, layout)).or_insert(i64::MAX);
                        *entry = (*entry).min(under);
                    }
                }
            }
        }
    }
    println!("{swaps} swaps");
    for (which, under) in &least {
        println!("{which:?}: {under}");
    }
    assert_eq!(swaps, 360);
    // By pool, way and layout (upward as written), the least a swap came
    // under its number.
    assert_eq!(
        least.into_iter().collect::<Vec<_>>(),
        [
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    false,
                    [-7_001, -600, -598]
                ),
                17_938
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    false,
                    [-7_001, 100, 102]
                ),
                19_509
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    false,
                    [-7_001, 7_000, 7_002]
                ),
                26_330
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), false, [-600, 100, 102]),
                12_012
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    false,
                    [0, 7_000, 7_002]
                ),
                18_096
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), false, [509, 512, 514]),
                11_008
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), false, [511, 512, 514]),
                10_787
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    false,
                    [511, 512, 6_000]
                ),
                15_786
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    false,
                    [511, 512, 7_000]
                ),
                16_857
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    true,
                    [-7_001, -600, -598]
                ),
                18_518
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    true,
                    [-7_001, 100, 102]
                ),
                18_376
            ),
            (
                (
                    "raydium-clmm-sol-usdc".to_string(),
                    true,
                    [-7_001, 7_000, 7_002]
                ),
                24_397
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), true, [-600, 100, 102]),
                11_093
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), true, [0, 7_000, 7_002]),
                18_163
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), true, [509, 512, 514]),
                11_009
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), true, [511, 512, 514]),
                10_913
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), true, [511, 512, 6_000]),
                16_972
            ),
            (
                ("raydium-clmm-sol-usdc".to_string(), true, [511, 512, 7_000]),
                17_430
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [-7_001, -600, -598]
                ),
                18_640
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [-7_001, 100, 102]
                ),
                20_219
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [-7_001, 7_000, 7_002]
                ),
                27_040
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [-600, 100, 102]
                ),
                12_801
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [0, 7_000, 7_002]
                ),
                18_808
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [509, 512, 514]
                ),
                11_714
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [511, 512, 514]
                ),
                11_490
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [511, 512, 6_000]
                ),
                16_495
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    false,
                    [511, 512, 7_000]
                ),
                17_592
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    true,
                    [-7_001, -600, -598]
                ),
                19_341
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    true,
                    [-7_001, 100, 102]
                ),
                19_199
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    true,
                    [-7_001, 7_000, 7_002]
                ),
                25_220
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    true,
                    [-600, 100, 102]
                ),
                11_925
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    true,
                    [0, 7_000, 7_002]
                ),
                18_985
            ),
            (
                ("raydium-clmm-token-2022".to_string(), true, [509, 512, 514]),
                11_832
            ),
            (
                ("raydium-clmm-token-2022".to_string(), true, [511, 512, 514]),
                11_736
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    true,
                    [511, 512, 6_000]
                ),
                17_795
            ),
            (
                (
                    "raydium-clmm-token-2022".to_string(),
                    true,
                    [511, 512, 7_000]
                ),
                18_277
            ),
        ]
    );
}

/// What a tick written on a walk's way is ([`a_written_walk`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// One unit of liquidity refers to it, and none moves.
    Unit,
    /// The recorded tick of orders, with no liquidity.
    Orders,
    /// The end of a position of this much of the pool's liquidity.
    Ends(u128),
    /// The recorded tick of orders, and the end of a position of this
    /// much.
    Both(u128),
}

/// **A walk written through `arrays`**, over a recorded pool: its own
/// bitmap and its extension emptied, its liquidity `liquidity`, its
/// vaults holding 2^62 so that the largest walks are paid; its price in
/// the first array, ten ticks into it upward and forty-five downward;
/// each array written with its ticks, by place, and named in the bitmap
/// that holds its bit.
fn a_written_walk(
    case: &Case,
    fresh: &Bench,
    pool: &Address,
    liquidity: u128,
    up: bool,
    arrays: &[(i32, &[(usize, Written)])],
) -> Bench {
    let program = MODULE.info().program;
    let state = PoolState::decode(&fresh.account(pool).unwrap().data).unwrap();
    let spacing = i32::from(state.tick_spacing);
    let span = state.array_span();
    let extension = dad_venue_raydium_clmm::program::bitmap_extension(pool).unwrap();
    let mut bench = fresh.clone();
    let template = case
        .accounts
        .iter()
        .find(|(_, account)| {
            account.owner == program
                && account.data.len() > INITIALIZED_TICKS_AT
                && account.data[8..40] == pool.to_bytes()
                && TickArray::decode(&account.data).is_some()
        })
        .map(|(key, _)| fresh.account(key).unwrap())
        .expect("a tick array of the pool");
    let orders = a_recorded_tick_of_orders("raydium-clmm-token-2022");
    let mut account = bench.account(pool).unwrap();
    account.data[904..904 + 128].fill(0);
    account.data[237..253].copy_from_slice(&liquidity.to_le_bytes());
    bench.svm.set_account(*pool, account).unwrap();
    let mut emptied = bench.account(&extension).unwrap();
    emptied.data[40..].fill(0);
    bench.svm.set_account(extension, emptied).unwrap();
    priced_at(
        &mut bench,
        pool,
        arrays[0].0 * span + if up { 10 } else { 45 } * spacing,
    );
    let state = bench.account(pool).unwrap().data;
    for at in [137usize, 169] {
        let vault = Address::new_from_array(state[at..at + 32].try_into().unwrap());
        let mut account = bench.account(&vault).unwrap();
        let held = u64::from_le_bytes(account.data[64..72].try_into().unwrap());
        let amount = 1u64 << 62;
        account.data[64..72].copy_from_slice(&amount.to_le_bytes());
        // Wrapped SOL is held as lamports too.
        if account.data[109..113] == [1, 0, 0, 0] {
            account.lamports = account.lamports - held + amount;
        }
        bench.svm.set_account(vault, account).unwrap();
    }
    for (index, ticks) in arrays {
        let start = index * span;
        let mut array = template.clone();
        array.data[40..].fill(0);
        array.data[40..44].copy_from_slice(&start.to_le_bytes());
        for (place, written) in *ticks {
            let at = TICKS_AT + place * TICK_LEN;
            let tick = &mut array.data[at..at + TICK_LEN];
            if matches!(written, Written::Orders | Written::Both(_)) {
                tick.copy_from_slice(&orders);
            }
            tick[..4].copy_from_slice(&(start + *place as i32 * spacing).to_le_bytes());
            match written {
                Written::Unit => tick[20..36].copy_from_slice(&1u128.to_le_bytes()),
                Written::Orders => {}
                Written::Ends(part) | Written::Both(part) => {
                    let net: i128 = if up { -(*part as i128) } else { *part as i128 };
                    tick[4..20].copy_from_slice(&net.to_le_bytes());
                    tick[20..36].copy_from_slice(&part.to_le_bytes());
                }
            }
        }
        array.data[INITIALIZED_TICKS_AT] = ticks.len() as u8;
        let key = dad_venue_raydium_clmm::program::tick_array(pool, start).unwrap();
        bench.svm.set_account(key, array).unwrap();
        let (own, at, bit) = bit_of_array(*index);
        let holder = if own { *pool } else { extension };
        let mut account = bench.account(&holder).unwrap();
        let mut word = u64::from_le_bytes(account.data[at..at + 8].try_into().unwrap());
        word |= 1 << bit;
        account.data[at..at + 8].copy_from_slice(&word.to_le_bytes());
        bench.svm.set_account(holder, account).unwrap();
    }
    bench
}

/// The amounts of a written walk: the largest input the pool takes, from
/// the least it takes up to 2^62 less an atom, an atom under it, and a quarter, a half
/// and three quarters of it.
fn written_amounts(bench: &Bench, pool: &dyn Pool, input: &Address) -> Vec<u64> {
    let cap = u64::MAX / 4;
    let takes =
        |amount: u64| quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST).is_ok();
    let mut most = 1_000u64;
    while !takes(most) {
        if most >= cap / 2 {
            return Vec::new();
        }
        most *= 2;
    }
    let mut none = cap;
    if takes(none) {
        most = none;
    } else {
        while none - most > 1 {
            let middle = most + (none - most) / 2;
            if takes(middle) {
                most = middle;
            } else {
                none = middle;
            }
        }
    }
    let parts = [6u64, 12, 18].map(|part| (u128::from(most) * u128::from(part) / 24) as u64);
    [most, most - 1].into_iter().chain(parts).collect()
}

/// Every swap of a written walk on `bench`, held to what a swap is held
/// to: by amount and mode, what its leg declared, what it burnt and its
/// turns. An exact-out pins what the exact-in of the amount pays.
fn written_swaps(
    what: &str,
    case: &Case,
    bench: &Bench,
    key: &Address,
    up: bool,
) -> Vec<(u64, Mode, u32, u64, u16)> {
    let opened = MODULE
        .open(&Candidate::account(*key), &bench.chain())
        .unwrap();
    let pair = opened.pair();
    let input = if up { pair.quote.mint } else { pair.base.mint };
    let mut swaps = Vec::new();
    for amount in written_amounts(bench, &*opened, &input) {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let asked = match mode {
                Mode::ExactIn => amount,
                Mode::ExactOut => {
                    match quote(bench, &*opened, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                        Ok(quoted) => quoted.amount,
                        Err(_) => continue,
                    }
                }
            };
            let what = format!("{what}: {asked} {mode:?}");
            // An output past what a vault holds is not a swap a chain
            // has.
            let out = match mode {
                Mode::ExactIn => quote(bench, &*opened, &input, asked, mode, Walk::WIDEST)
                    .map_or(0, |quoted| quoted.amount),
                Mode::ExactOut => asked,
            };
            if out >= 1 << 62 {
                continue;
            }
            if let Some((declared, burnt, turns)) =
                held_swap(&what, case, bench, &*opened, &input, asked, mode)
            {
                swaps.push((asked, mode, declared, burnt, turns));
            }
        }
    }
    swaps
}

/// The recorded pool at `key` with its liquidity written at `liquidity`
/// (the ticks' own moves as they are) and its vaults holding 2^62.
fn at_liquidity(fresh: &Bench, key: &Address, liquidity: u128) -> Bench {
    let mut bench = fresh.clone();
    let mut account = bench.account(key).unwrap();
    account.data[237..253].copy_from_slice(&liquidity.to_le_bytes());
    bench.svm.set_account(*key, account).unwrap();
    let state = bench.account(key).unwrap().data;
    for at in [137usize, 169] {
        let vault = Address::new_from_array(state[at..at + 32].try_into().unwrap());
        let mut account = bench.account(&vault).unwrap();
        let held = u64::from_le_bytes(account.data[64..72].try_into().unwrap());
        let amount = 1u64 << 62;
        account.data[64..72].copy_from_slice(&amount.to_le_bytes());
        // Wrapped SOL is held as lamports too.
        if account.data[109..113] == [1, 0, 0, 0] {
            account.lamports = account.lamports - held + amount;
        }
        bench.svm.set_account(vault, account).unwrap();
    }
    bench
}

/// **A walk across arrays, a tick each**: from array `k`, `n` arrays one
/// after the other upward (`up`) or downward, a tick ahead of the price in the
/// first and one at the twenty-sixth place of each other, `written`.
fn across(
    case: &Case,
    fresh: &Bench,
    key: &Address,
    liquidity: u128,
    (up, k, n): (bool, i32, i32),
    written: Written,
) -> Bench {
    let first = [(if up { 30 } else { 20 }, Written::Unit)];
    let each = [(25, written)];
    let arrays: Vec<(i32, &[(usize, Written)])> = (0..=n)
        .map(|i| {
            let index = if up { k + i } else { k - i };
            (index, if i == 0 { &first[..] } else { &each[..] })
        })
        .collect();
    a_written_walk(case, fresh, key, liquidity, up, &arrays)
}

/// **A leg declares each array its walk comes to, and each tick of limit
/// orders it fills.** A turn that leaves its array for the next searches
/// the bitmaps and loads the array, and burns more than a turn within an
/// array; a turn that fills a tick's orders more than one that crosses
/// liquidity. Written ([`across`]), on the dense pool and on the pool
/// under Token-2022: walks across one, two, four and eight arrays, a tick
/// in each, of orders, of a sixteenth of the pool's liquidity ending, or
/// both; upward from array 100 and downward from −101 at a liquidity of
/// 10^9, and at the places and liquidities where the search found each
/// number: upward from 512 at 2^64 and downward from 511 at 2^65. At the
/// largest input the pool takes and parts of it, with the input pinned
/// and with the output pinned: every swap is held to what a swap is held
/// to, and its leg declares no less than it burnt. By what the ticks are
/// and the liquidity, the least a swap came under its number is pinned.
#[test]
fn a_leg_declares_each_array_its_walk_comes_to_and_the_orders_it_fills() {
    use std::collections::BTreeMap;
    let mut least: BTreeMap<(&str, u32), i64> = BTreeMap::new();
    let mut swaps = 0u32;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            if state.tick_spacing != 1 {
                continue;
            }
            for (bits, up, k) in [
                (0, true, 100),
                (0, false, -101),
                (64, true, 512),
                (65, false, 511),
            ] {
                let liquidity = if bits == 0 {
                    1_000_000_000
                } else {
                    (1u128 << bits) + 12_345
                };
                for n in [1, 2, 4, 8] {
                    for (kind, written) in [
                        ("orders", Written::Orders),
                        ("liquidity", Written::Ends(liquidity / 16)),
                        ("both", Written::Both(liquidity / 16)),
                    ] {
                        let bench = across(&case, &fresh, &key, liquidity, (up, k, n), written);
                        let what = format!("{name}: {kind}, {n} from {k}, up {up}, 2^{bits}");
                        for (.., declared, burnt, _) in
                            written_swaps(&what, &case, &bench, &key, up)
                        {
                            swaps += 1;
                            let under = i64::from(declared) - burnt as i64;
                            let entry = least.entry((kind, bits)).or_insert(i64::MAX);
                            *entry = (*entry).min(under);
                        }
                    }
                }
            }
        }
    }
    println!("{swaps} swaps");
    for (which, under) in &least {
        println!("{which:?}: {under}");
    }
    assert_eq!(swaps, 960);
    // By the ticks and the liquidity's bits (0 for 10^9): the least a
    // swap came under its number.
    assert_eq!(
        least.into_iter().collect::<Vec<_>>(),
        [
            (("both", 0), 25_415),
            (("both", 64), 8_638),
            (("both", 65), 8_566),
            (("liquidity", 0), 9_808),
            (("liquidity", 64), 6_103),
            (("liquidity", 65), 169),
            (("orders", 0), 24_926),
            (("orders", 64), 8_141),
            (("orders", 65), 8_566),
        ]
    );
}

/// **A leg declares what its swap burns at the numbers a pool holds**:
/// the search the module's own numbers were set by, run again on a part
/// of its states. Each recorded pool as it is and with its liquidity
/// raised by 2^64, 2^96 and 2^120 (the ticks' own moves as they are, its
/// vaults holding 2^62), a ladder of inputs from a thousand atoms by
/// fours up to 2^62 each way, with the input pinned and with the output
/// pinned at what that pays, where that is less than a vault holds; and
/// the three arrays of the closest state
/// before, written ([`a_written_walk`]) on the dense pool and on the pool
/// under Token-2022, a tick ahead of the price, then a tick of orders or
/// one on which a position of half the liquidity ends, then a tick, at
/// seven places along the scale both ways and at a liquidity of 10^9 and
/// of 2^64, the largest input the pool takes and parts of it. Every swap
/// is held to what a swap is held to, and its leg declares no less than
/// it burnt. By the kind of state, the closest a swap came to its number
/// is pinned; the swaps that set the numbers are held apart
/// (`the_swap_that_set_each_number_comes_a_hundred_under_it`).
#[test]
fn a_leg_declares_what_its_swap_burns_at_the_numbers_a_pool_holds() {
    use std::collections::BTreeMap;
    let mut closest: BTreeMap<String, i64> = BTreeMap::new();
    let mut swaps = 0u32;
    let mut keep = |kind: String, under: i64| {
        swaps += 1;
        let entry = closest.entry(kind).or_insert(i64::MAX);
        *entry = (*entry).min(under);
    };
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
            for bits in [0u32, 64, 96, 120] {
                let liquidity = if bits == 0 {
                    state.liquidity
                } else {
                    state.liquidity + (1u128 << bits)
                };
                let bench = at_liquidity(&fresh, &key, liquidity);
                let opened = MODULE
                    .open(&Candidate::account(key), &bench.chain())
                    .unwrap();
                let pair = opened.pair();
                for input in [pair.base.mint, pair.quote.mint] {
                    let mut size = 1_000u64;
                    while size < 1 << 62 {
                        for mode in [Mode::ExactIn, Mode::ExactOut] {
                            // An output past what a vault holds is not
                            // a swap a chain has.
                            let paid = match quote(
                                &bench,
                                &*opened,
                                &input,
                                size,
                                Mode::ExactIn,
                                Walk::WIDEST,
                            ) {
                                Ok(quoted) if quoted.amount < 1 << 62 => quoted.amount,
                                _ => continue,
                            };
                            let asked = match mode {
                                Mode::ExactIn => size,
                                Mode::ExactOut => paid,
                            };
                            let what =
                                format!("{name}, 2^{bits} more: {asked} of {input} {mode:?}");
                            if let Some((declared, burnt, _)) =
                                held_swap(&what, &case, &bench, &*opened, &input, asked, mode)
                            {
                                keep(
                                    format!("{name}, the ladder"),
                                    i64::from(declared) - burnt as i64,
                                );
                            }
                        }
                        size *= 4;
                    }
                }
            }
            if state.tick_spacing != 1 {
                continue;
            }
            for liquidity in [1_000_000_000u128, (1 << 64) + 12_345] {
                for up in [true, false] {
                    for k in [-3_000, -1_023, -511, 0, 511, 1_023, 3_000] {
                        let arrays = if up {
                            [k - 1, k, k + 2]
                        } else {
                            [k + 1, k, k - 2]
                        };
                        let (first, last) = if up { (30, 20) } else { (20, 30) };
                        for (kind, written) in [
                            ("orders", Written::Orders),
                            ("ends", Written::Ends(liquidity / 2)),
                        ] {
                            let bench = a_written_walk(
                                &case,
                                &fresh,
                                &key,
                                liquidity,
                                up,
                                &[
                                    (arrays[0], &[(first, Written::Unit)]),
                                    (arrays[1], &[(25, written)]),
                                    (arrays[2], &[(last, Written::Unit)]),
                                ],
                            );
                            let what = format!("{name}: {arrays:?} {kind} at {liquidity}");
                            for (.., declared, burnt, _) in
                                written_swaps(&what, &case, &bench, &key, up)
                            {
                                keep(
                                    format!("three arrays, {kind}"),
                                    i64::from(declared) - burnt as i64,
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    println!("{swaps} swaps");
    for (kind, under) in &closest {
        println!("{kind}: {under}");
    }
    assert_eq!(swaps, 1_844);
    // By the kind of state: the closest a swap came to its number.
    assert_eq!(
        closest.into_iter().collect::<Vec<_>>(),
        [
            ("raydium-clmm-dynamic-fee, the ladder".to_string(), 17_801),
            ("raydium-clmm-fee-on-token-0, the ladder".to_string(), 6_602),
            ("raydium-clmm-sol-usdc, the ladder".to_string(), 165),
            ("raydium-clmm-token-2022, the ladder".to_string(), 10_684),
            ("raydium-clmm-transfer-fee, the ladder".to_string(), 7_664),
            ("three arrays, ends".to_string(), 6_218),
            ("three arrays, orders".to_string(), 6_218),
        ]
    );
}

/// **The swap that set each of the module's own numbers comes a hundred
/// units under it**, or the pair of swaps that set it differs by it.
/// Each is run again here:
///
/// - the fixed part, the most a swap of the search burnt past all else
///   its leg declares, and a hundred units: a swap of one turn on the
///   dense pool, its liquidity raised by 2^120, 2^52 thousand lamports
///   of SOL in, within the price's array;
/// - the number for each array a walk comes to, the least that holds the
///   walks of the search with the fixed part: across eight arrays of a
///   sixteenth of the liquidity ending, downward from 511, on the dense
///   pool at a liquidity of 2^65, the largest input it takes less an
///   atom, a hundred units and four (the number rounded up);
/// - a reward's, the most one burnt in the search, and a hundred units:
///   on the pool under Token-2022 at a liquidity of 2^64, a reward of
///   2^103 − 1 a second brought up over a year, the same swap without
///   it beside it;
/// - a tick of orders', the most eight of them burnt over eight ticks of
///   liquidity at the same place, an eighth of it: upward from 512 on
///   the pool under Token-2022 at a liquidity of 2^64, the most each
///   walk burnt;
/// - a word read toward the pool's own bitmap, the most a walk of three
///   turns burnt over the same walk from one array nearer: downward from
///   1,025 and from 1,024 on the dense pool, a tick of orders in the
///   second array, at a liquidity of 10^9.
///
/// A swap's hundred is past what its leg declares for the trader's two
/// accounts at their costliest, which as the token programs make them
/// burn nothing more. The swaps of the fixed part and of the arrays are
/// sent again with the accounts at their costliest
/// ([`Bench::costliest_own`], the one the swap takes from allowed
/// exactly what it takes), and the fixed part's also with USDC moved to
/// Token-2022, the recipient's account then one its owner can leave at a
/// cost of some hundreds of units: how far under its leg each burnt is
/// pinned, and without the count of the accounts that last one is past.
#[test]
fn the_swap_that_set_each_number_comes_a_hundred_under_it() {
    let dense = recorded(&format!("{CASES}sol-usdc")).remove(0);
    let token_2022 = recorded(&format!("{CASES}token-2022")).remove(0);
    let key_of = |(_, case, fresh): &(String, Case, Bench)| pools(case, fresh).remove(0).key();
    let (dense_key, t22_key) = (key_of(&dense), key_of(&token_2022));
    let mut found = Vec::new();

    // The fixed part.
    {
        let (_, case, fresh) = &dense;
        let recorded_l = PoolState::decode(&fresh.account(&dense_key).unwrap().data)
            .unwrap()
            .liquidity;
        let bench = at_liquidity(fresh, &dense_key, recorded_l + (1 << 120));
        let opened = MODULE
            .open(&Candidate::account(dense_key), &bench.chain())
            .unwrap();
        let input = opened.pair().base.mint;
        let amount = 4_503_599_627_370_496_000;
        let (declared, burnt, turns) = held_swap(
            "the fixed part",
            case,
            &bench,
            &*opened,
            &input,
            amount,
            Mode::ExactIn,
        )
        .unwrap();
        let wallets = i64::from(wallets_declared(&bench, &*opened, &input));
        let (at, costliest) = held_swap_at_the_costliest(
            "the fixed part",
            case,
            &bench,
            &*opened,
            &input,
            amount,
            Mode::ExactIn,
        );
        found.push((
            "the fixed part",
            i64::from(declared) - wallets - burnt as i64,
            Some(i64::from(at) - costliest as i64),
            turns,
        ));
        // The same with USDC moved to Token-2022, its accounts with it:
        // the recipient's account of USDC is one its owner can leave at
        // a cost of some hundreds of units. Its transfer from the pool's
        // vault burns under its mint's number.
        let mut moved = bench.clone();
        to_token_2022(&mut moved, case, &opened.pair().quote.mint);
        let opened = MODULE
            .open(&Candidate::account(dense_key), &moved.chain())
            .unwrap();
        let what = "the fixed part, USDC under Token-2022";
        let (declared, burnt, turns) =
            held_swap(what, case, &moved, &*opened, &input, amount, Mode::ExactIn).unwrap();
        let wallets = i64::from(wallets_declared(&moved, &*opened, &input));
        let (at, costliest) =
            held_swap_at_the_costliest(what, case, &moved, &*opened, &input, amount, Mode::ExactIn);
        found.push((
            what,
            i64::from(declared) - wallets - burnt as i64,
            Some(i64::from(at) - costliest as i64),
            turns,
        ));
    }
    // An array a walk comes to.
    {
        let (_, case, fresh) = &dense;
        let liquidity = (1u128 << 65) + 12_345;
        let bench = across(
            case,
            fresh,
            &dense_key,
            liquidity,
            (false, 511, 8),
            Written::Ends(liquidity / 16),
        );
        let opened = MODULE
            .open(&Candidate::account(dense_key), &bench.chain())
            .unwrap();
        let input = opened.pair().base.mint;
        let amount = 158_786_542_679_470_587;
        let (declared, burnt, turns) = held_swap(
            "an array",
            case,
            &bench,
            &*opened,
            &input,
            amount,
            Mode::ExactIn,
        )
        .unwrap();
        let wallets = i64::from(wallets_declared(&bench, &*opened, &input));
        let (at, costliest) = held_swap_at_the_costliest(
            "an array",
            case,
            &bench,
            &*opened,
            &input,
            amount,
            Mode::ExactIn,
        );
        found.push((
            "an array",
            i64::from(declared) - wallets - burnt as i64,
            Some(i64::from(at) - costliest as i64),
            turns,
        ));
    }
    // A reward.
    {
        let (_, case, fresh) = &token_2022;
        let plain = at_liquidity(fresh, &t22_key, (1 << 64) + 12_345);
        let mut rewarded = plain.clone();
        let now = plain.clock().unix_timestamp as u64;
        let year = 31_536_000;
        reward_at(
            &mut rewarded,
            &t22_key,
            0,
            (2, now - year - 86_400, now + 86_400, now - year),
            (1 << 103) - 1,
        );
        let mut each = Vec::new();
        for bench in [&plain, &rewarded] {
            let opened = MODULE
                .open(&Candidate::account(t22_key), &bench.chain())
                .unwrap();
            let input = opened.pair().quote.mint;
            each.push(
                held_swap(
                    "a reward",
                    case,
                    bench,
                    &*opened,
                    &input,
                    1_000_000,
                    Mode::ExactIn,
                )
                .unwrap(),
            );
        }
        let ((plain_declared, plain_burnt, _), (declared, burnt, turns)) = (each[0], each[1]);
        found.push((
            "a reward",
            i64::from(declared - plain_declared) - (burnt - plain_burnt) as i64,
            None,
            turns,
        ));
    }
    // A tick of orders, and a word read inward: the most each walk of a
    // pair burnt, and what the leg of each declared there.
    let most = |bench: &Bench, case: &Case, key: &Address, up: bool, turns: Option<u16>| {
        written_swaps("a pair", case, bench, key, up)
            .into_iter()
            .filter(|(.., t)| turns.is_none_or(|turns| *t == turns))
            .map(|(.., declared, burnt, _)| (burnt, declared))
            .max()
            .unwrap()
    };
    {
        let (_, case, fresh) = &token_2022;
        let liquidity = (1u128 << 64) + 12_345;
        let orders = across(
            case,
            fresh,
            &t22_key,
            liquidity,
            (true, 512, 8),
            Written::Orders,
        );
        let ends = across(
            case,
            fresh,
            &t22_key,
            liquidity,
            (true, 512, 8),
            Written::Ends(liquidity / 16),
        );
        let (o, l) = (
            most(&orders, case, &t22_key, true, Some(9)),
            most(&ends, case, &t22_key, true, Some(9)),
        );
        found.push((
            "eight ticks of orders",
            i64::from(o.1 - l.1) - (o.0 - l.0) as i64,
            None,
            9,
        ));
    }
    {
        let (_, case, fresh) = &dense;
        let walk = |first: i32| {
            a_written_walk(
                case,
                fresh,
                &dense_key,
                1_000_000_000,
                false,
                &[
                    (first, &[(20, Written::Unit)]),
                    (1_023, &[(25, Written::Orders)]),
                    (1_021, &[(30, Written::Unit)]),
                ],
            )
        };
        let (nearer, further) = (
            most(&walk(1_024), case, &dense_key, false, Some(3)),
            most(&walk(1_025), case, &dense_key, false, Some(3)),
        );
        found.push((
            "a word read inward",
            i64::from(further.1 - nearer.1) - (further.0 - nearer.0) as i64,
            None,
            3,
        ));
    }
    println!("{found:?}");
    // By number: how far under the leg's number the swap came, past what
    // it declares for the trader's accounts at their costliest, or the
    // pair of swaps under what its legs declared apart; the same swap
    // with the accounts at their costliest, how far under; and the
    // turns.
    assert_eq!(
        found,
        [
            ("the fixed part", 100, Some(105), 1),
            ("the fixed part, USDC under Token-2022", 220, Some(223), 1),
            ("an array", 104, Some(109), 9),
            ("a reward", 100, None, 1),
            ("eight ticks of orders", 3, None, 9),
            ("a word read inward", 0, None, 3),
        ]
    );
}
