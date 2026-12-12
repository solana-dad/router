//! **The Orca Whirlpool module against Orca's program.**
//!
//! Every recorded pool is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison. States the chain does not show are
//! written from a recorded pool, each proof saying what it wrote.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    creations, holds, is_an_error_of, is_the_venues, moves_what_the_leg_says, names,
    one_atom_short, quote, recorded, request, swap, swap_alone, unaccounted, venue_refuses,
    with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_tx::budget::COMPUTE_UNITS_MOST;
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Quoted, Refusal, Role, Venue, Walk,
};
use dad_venue_orca_whirlpool::accounts::{Oracle, PoolState, TickArray};
use dad_venue_orca_whirlpool::program::{self, PROGRAM};
use dad_venue_orca_whirlpool::tick;
use dad_venue_orca_whirlpool::MODULE;
use solana_account::Account as Stored;

const CASES: &str = "orca-whirlpool-";

/// The amounts every pool is asked for, each way: from an atom to more
/// than any of the recorded pools holds.
const LADDER: [u64; 9] = [
    1,
    1_000,
    100_000,
    10_000_000,
    1_000_000_000,
    20_000_000_000,
    500_000_000_000,
    10_000_000_000_000,
    1_000_000_000_000_000,
];

/// The program's own errors, by their numbers and the names its log gives
/// them. For a swap past its limit: an exact-in swap that would pay less
/// than its minimum (`AmountOutBelowMinimum`), a pinned output that would
/// take more than its maximum (`AmountInAboveMaximum`).
const TOO_LITTLE_PAID: u32 = 6_036;
const TOO_MUCH_TAKEN: u32 = 6_037;
/// For a swap it refuses: one that walks past the tick arrays its
/// instruction names (`TickArraySequenceInvalidIndex`), a pinned output
/// the pool cannot deliver whole (`PartialFillError`), an amount of which
/// nothing is left to trade (`ZeroTradableAmount`), a price already at the
/// end of the scale that way (`InvalidSqrtPriceLimitDirection`).
const PAST_THE_ARRAYS: u32 = 6_038;
const NOT_FILLED: u32 = 6_057;
const NOTHING_TO_TRADE: u32 = 6_035;
const AT_THE_END: u32 = 6_034;
/// For a pool that does not trade now: trading not enabled yet
/// (`TradeIsNotEnabled`), a clock behind the pool's (`InvalidTimestamp`).
const NOT_ENABLED: u32 = 6_064;
const CLOCK_BEHIND: u32 = 6_022;
/// For what it is handed: a tick array of another pool
/// (`DifferentWhirlpoolTickArrayAccount`), a mint that calls a program on
/// transfer and no accounts for it (`NoExtraAccountsForTransferHook`).
const ANOTHER_POOLS_ARRAY: u32 = 6_056;
const NO_HOOK_ACCOUNTS: u32 = 6_050;
/// By the framework the program is written in: an account it writes named
/// read-only (`ConstraintMut`, `AccountNotMutable`), an account that is
/// not the program's (`AccountOwnedByWrongProgram`), one whose first bytes
/// are another kind's (`AccountDiscriminatorMismatch`).
const NOT_WRITABLE: u32 = 2_000;
const NOT_MUTABLE: u32 = 3_006;
const NOT_THE_PROGRAMS: u32 = 3_007;
const ANOTHER_KIND: u32 = 3_002;

/// The pools of a case: the accounts the module calls a pool.
fn pools(case: &Case, bench: &Bench) -> Vec<Arc<dyn Pool>> {
    let info = MODULE.info();
    let found: Vec<Arc<dyn Pool>> = case
        .accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .map(|(key, _)| open(bench, key))
        .collect();
    assert!(!found.is_empty(), "a case with no pool");
    found
}

/// The one pool of the case named `name`, on a bench of its own.
fn case(name: &str) -> (Case, Bench, Arc<dyn Pool>) {
    let (found, case, bench) = recorded(&format!("{CASES}{name}")).remove(0);
    assert_eq!(found, format!("{CASES}{name}"));
    let pool = pools(&case, &bench).remove(0);
    (case, bench, pool)
}

fn open(bench: &Bench, key: &Address) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(*key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

fn mints(pool: &dyn Pool) -> [Address; 2] {
    let pair = pool.pair();
    [pair.base.mint, pair.quote.mint]
}

fn state(bench: &Bench, pool: &Address) -> PoolState {
    PoolState::decode(&bench.account(pool).unwrap().data).unwrap()
}

/// **What the program says a swap did**, read from the event it logs for
/// the one swap of a transaction (`Traded`): after its eight bytes the
/// pool, the direction, the price before and after, what the swap took
/// and what it sent, what each mint withheld of those two, and the fee it
/// charged, in the liquidity's part and the protocol's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Traded {
    pool: Address,
    a_to_b: bool,
    post_sqrt_price: u128,
    input: u64,
    output: u64,
    input_withheld: u64,
    output_withheld: u64,
    lp_fee: u64,
    protocol_fee: u64,
}

fn traded(logs: &[String]) -> Traded {
    let mut events = logs
        .iter()
        .filter_map(|line| line.strip_prefix("Program data: "))
        .filter_map(dad_conformance::rpc::unbase64)
        .filter(|data| data.len() > 8 && data[..8] == program::TRADED_EVENT);
    let data = events.next().expect("no event of a swap in the logs");
    assert!(events.next().is_none(), "two swaps in one transaction");
    assert_eq!(
        data.len(),
        121,
        "the event of a swap, as this build logs it"
    );
    let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
    Traded {
        pool: Address::new_from_array(data[8..40].try_into().unwrap()),
        a_to_b: data[40] != 0,
        post_sqrt_price: u128::from_le_bytes(data[57..73].try_into().unwrap()),
        input: word(73),
        output: word(81),
        input_withheld: word(89),
        output_withheld: word(97),
        lp_fee: word(105),
        protocol_fee: word(113),
    }
}

/// **The fee a quote states is the fee the program charged**, for a swap
/// `ran` at that quote on `pool`, whose account was `was` before it.
///
/// The program says what it charged in the event it logs, read as this
/// swap's by its pool, its direction and its two amounts: what the swap
/// took is what the trader gave, and what it sent less what the output's
/// mint withheld is what the trader received. The fee is the liquidity's
/// part and the protocol's together, in the token that went in, and the
/// quote's is that sum to the atom. The pool's account says the same of
/// the protocol's part: what it owes the protocol in the input's token
/// moved by it, and in the other token not at all. And the pool the swap
/// left is priced where the event says.
fn the_fee_is_the_programs(
    what: &str,
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    was: &PoolState,
    quoted: &Quoted,
    ran: &Ran,
) -> Traded {
    let event = traded(&ran.outcome.logs);
    let pair = pool.pair();
    let a_to_b = *input == pair.base.mint;
    let given = (-ran.outcome.token_delta(&ran.leg.source)) as u64;
    let received = ran.outcome.token_delta(&ran.leg.destination) as u64;
    assert_eq!(event.pool, pool.key(), "{what}: the event's pool");
    assert_eq!(event.a_to_b, a_to_b, "{what}: the event's direction");
    assert_eq!(event.input, given, "{what}: what the event says went in");
    assert_eq!(
        event.output - event.output_withheld,
        received,
        "{what}: what the event says came out, less what the mint withheld"
    );
    assert_eq!(quoted.fee_mint, *input, "{what}: the fee's mint");
    assert_eq!(
        event.lp_fee + event.protocol_fee,
        quoted.fee_amount,
        "{what}: the fee the program says it charged against the quote's"
    );
    let is = state(bench, &pool.key());
    let owed = |state: &PoolState| {
        if a_to_b {
            (state.protocol_fee_owed_a, state.protocol_fee_owed_b)
        } else {
            (state.protocol_fee_owed_b, state.protocol_fee_owed_a)
        }
    };
    assert_eq!(
        owed(&is),
        (owed(was).0 + event.protocol_fee, owed(was).1),
        "{what}: what the pool owes the protocol"
    );
    assert_eq!(
        is.sqrt_price, event.post_sqrt_price,
        "{what}: the price the swap left"
    );
    event
}

/// **A leg declares no less than its instruction burnt**, and no more
/// than a fifth and four thousand units over it: the module's number is a
/// ceiling of the program's burn, and close to it. `Ok` is how far over.
fn declared_over_burnt(ran: &Ran) -> Result<u64, String> {
    let (declared, burnt) = (u64::from(ran.leg.compute_units), ran.leg_units());
    if declared < burnt {
        return Err(format!(
            "the leg declares {declared} units and burnt {burnt}"
        ));
    }
    Ok(declared - burnt)
}

/// A request for the quote `quoted` of `amount` of `input` in `mode`,
/// with the turns the quote walked.
fn request_of(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
    quoted: &Quoted,
) -> LegReq {
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let mut req = request(bench, pool, input, amount_in, amount_out, mode);
    req.walk_steps = quoted.walk_steps;
    req
}

/// What a swap gave and received: what left the leg's source and what
/// reached its destination.
fn moved(ran: &Ran) -> (u64, u64) {
    (
        (-ran.outcome.token_delta(&ran.leg.source)) as u64,
        ran.outcome.token_delta(&ran.leg.destination) as u64,
    )
}

// --- states the chain does not show, written ------------------------------------

fn rewrite(bench: &mut Bench, key: &Address, change: impl FnOnce(&mut Vec<u8>)) {
    let mut account = bench
        .account(key)
        .unwrap_or_else(|| panic!("{key} is not on the bench"));
    change(&mut account.data);
    bench.svm.set_account(*key, account).unwrap();
}

/// Writes an account of `owner` with `data`, at the rent of its length.
fn write(bench: &mut Bench, key: &Address, owner: &Address, data: Vec<u8>) {
    let lamports = bench.svm.minimum_balance_for_rent_exemption(data.len());
    let account = Stored {
        lamports,
        data,
        owner: *owner,
        executable: false,
        rent_epoch: u64::MAX,
    };
    bench.svm.set_account(*key, account).unwrap();
}

fn remove(bench: &mut Bench, key: &Address) {
    bench.svm.set_account(*key, Stored::default()).unwrap();
    assert!(bench.account(key).is_none(), "{key}");
}

/// Both vaults of the pool hold half of what a token account can: a
/// written state does not run out of tokens before it runs out of
/// liquidity.
fn fill_vaults(bench: &mut Bench, pool: &Address) {
    let state = state(bench, pool);
    for vault in [state.token_vault_a, state.token_vault_b] {
        rewrite(bench, &vault, |d| {
            d[64..72].copy_from_slice(&(u64::MAX / 2).to_le_bytes());
        });
    }
}

/// The pool's price written at `tick` exactly, with `liquidity` in range.
fn price_at(bench: &mut Bench, pool: &Address, tick_current: i32, liquidity: u128) {
    let sqrt_price = tick::sqrt_price_at_tick(tick_current).unwrap();
    rewrite(bench, pool, |d| {
        d[49..65].copy_from_slice(&liquidity.to_le_bytes());
        d[65..81].copy_from_slice(&sqrt_price.to_le_bytes());
        d[81..85].copy_from_slice(&tick_current.to_le_bytes());
    });
}

/// The bytes of a tick in an array: whether it is initialized, its net
/// and its gross liquidity, and the counters a swap moves.
const TICK_LEN: usize = 113;

/// **A tick array of `pool` written at its address**, of fixed length or
/// dynamic, with the ticks at the places of `on` initialized, each with
/// its net liquidity.
fn write_array(
    bench: &mut Bench,
    pool: &Address,
    start_tick: i32,
    dynamic: bool,
    on: &[(usize, i128)],
) -> Address {
    let (key, _) = program::tick_array(pool, start_tick).unwrap();
    let mut data = Vec::new();
    if dynamic {
        data.extend_from_slice(&program::account::DYNAMIC_TICK_ARRAY);
        data.extend_from_slice(&start_tick.to_le_bytes());
        data.extend_from_slice(pool.as_ref());
        let bitmap = on.iter().fold(0u128, |bits, (place, _)| bits | 1 << place);
        data.extend_from_slice(&bitmap.to_le_bytes());
        for place in 0..88 {
            match on.iter().find(|(at, _)| *at == place) {
                Some((_, net)) => {
                    data.push(1);
                    data.extend_from_slice(&net.to_le_bytes());
                    data.extend_from_slice(&net.unsigned_abs().to_le_bytes());
                    data.extend_from_slice(&[0; TICK_LEN - 33]);
                }
                None => data.push(0),
            }
        }
    } else {
        data = vec![0u8; TickArray::FIXED_LEN];
        data[..8].copy_from_slice(&program::account::TICK_ARRAY);
        data[8..12].copy_from_slice(&start_tick.to_le_bytes());
        for (place, net) in on {
            let at = 12 + place * TICK_LEN;
            data[at] = 1;
            data[at + 1..at + 17].copy_from_slice(&net.to_le_bytes());
            data[at + 17..at + 33].copy_from_slice(&net.unsigned_abs().to_le_bytes());
        }
        data[TickArray::FIXED_LEN - 32..].copy_from_slice(pool.as_ref());
    }
    write(bench, &key, &PROGRAM, data);
    key
}

/// What an oracle is written with.
#[derive(Debug, Clone, Copy)]
struct OracleOf {
    trade_enable: u64,
    filter_period: u16,
    decay_period: u16,
    reduction_factor: u16,
    control_factor: u32,
    max_accumulator: u32,
    group_size: u16,
    major_ticks: u16,
    last_reference_update: u64,
    last_major_swap: u64,
    volatility_reference: u32,
    reference_group: i32,
    accumulator: u32,
}

/// **`pool`, of a fixed fee tier, made again at an adaptive one**, as
/// the program makes the only pools it writes an oracle for. The tier is
/// in a pool's address, and the address signs for its vaults: the pool's
/// account is written at the address of the tier `spacing | 0x0400`, with
/// that address's bump, its two vaults made the new address's, and each
/// tick array of it held around its price written again at the new
/// address's array. The pool at the old address is left as it was. The
/// new address.
fn made_adaptive(bench: &mut Bench, pool: &Address) -> Address {
    let was = state(bench, pool);
    assert_eq!(was.fee_tier_index, was.tick_spacing, "{pool}: a fixed tier");
    let tier = was.tick_spacing | 0x0400;
    let (key, bump) = program::whirlpool(
        &was.whirlpools_config,
        &was.token_mint_a,
        &was.token_mint_b,
        tier,
    )
    .unwrap();
    let mut account = bench.account(pool).expect("the pool");
    account.data[40] = bump;
    account.data[43..45].copy_from_slice(&tier.to_le_bytes());
    bench.svm.set_account(key, account).unwrap();
    for vault in [was.token_vault_a, was.token_vault_b] {
        rewrite(bench, &vault, |d| d[32..64].copy_from_slice(key.as_ref()));
    }
    let width = 88 * i32::from(was.tick_spacing);
    let near = was.tick_current.div_euclid(width) * width;
    for start in (-64..=64).map(|k| near + k * width) {
        let (from, _) = program::tick_array(pool, start).unwrap();
        let Some(mut array) = bench.account(&from) else {
            continue;
        };
        let at = if array.data[..8] == program::account::TICK_ARRAY {
            TickArray::FIXED_LEN - 32
        } else {
            12
        };
        array.data[at..at + 32].copy_from_slice(key.as_ref());
        let (to, _) = program::tick_array(&key, start).unwrap();
        bench.svm.set_account(to, array).unwrap();
    }
    key
}

/// **An oracle of `pool` written at its address**: a pool with an adaptive
/// fee. The program makes one only with a pool of an adaptive tier
/// ([`made_adaptive`]): a module reads no oracle on a fixed tier.
fn write_oracle(bench: &mut Bench, pool: &Address, of: &OracleOf) -> Address {
    let mut d = vec![0u8; Oracle::LEN];
    d[..8].copy_from_slice(&program::account::ORACLE);
    d[8..40].copy_from_slice(pool.as_ref());
    d[40..48].copy_from_slice(&of.trade_enable.to_le_bytes());
    d[48..50].copy_from_slice(&of.filter_period.to_le_bytes());
    d[50..52].copy_from_slice(&of.decay_period.to_le_bytes());
    d[52..54].copy_from_slice(&of.reduction_factor.to_le_bytes());
    d[54..58].copy_from_slice(&of.control_factor.to_le_bytes());
    d[58..62].copy_from_slice(&of.max_accumulator.to_le_bytes());
    d[62..64].copy_from_slice(&of.group_size.to_le_bytes());
    d[64..66].copy_from_slice(&of.major_ticks.to_le_bytes());
    d[82..90].copy_from_slice(&of.last_reference_update.to_le_bytes());
    d[90..98].copy_from_slice(&of.last_major_swap.to_le_bytes());
    d[98..102].copy_from_slice(&of.volatility_reference.to_le_bytes());
    d[102..106].copy_from_slice(&of.reference_group.to_le_bytes());
    d[106..110].copy_from_slice(&of.accumulator.to_le_bytes());
    let (key, _) = program::oracle(pool).unwrap();
    write(bench, &key, &PROGRAM, d);
    key
}

// --- the recorded pools -----------------------------------------------------------

/// **A case holds what its swaps read and name**, for each of the
/// bench's wallets and in each mode: every account the module asks for,
/// each way and as wide as a walk goes, and every account a leg names,
/// was recorded or was asked for at the slot and found absent.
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
                for who in 0..WALLETS {
                    let bench = fresh.as_wallet(who);
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        for amount in LADDER {
                            let Ok(quoted) =
                                quote(&bench, &*pool, &input, amount, mode, Walk::WIDEST)
                            else {
                                continue;
                            };
                            let req = request_of(&bench, &*pool, &input, amount, mode, &quoted);
                            let leg = pool
                                .leg(&req, &bench.chain(), &bench.clock())
                                .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                            let keys = names(&leg);
                            named += keys.len();
                            assert_eq!(unaccounted(&case, &fresh, keys), [], "{what}: named");
                        }
                    }
                }
            }
        }
    }
    println!("{read} addresses read, {named} named");
    // A leg names the oracle's address on every pool; a quote reads it on
    // a pool of an adaptive tier alone.
    assert_eq!((read, named), (72, 36_880), "read, named");
}

/// What one ladder of swaps did.
#[derive(Debug, Default, PartialEq, Eq)]
struct Ladder {
    /// Ran at the quote, and held to every point.
    ran: u32,
    /// Refused by the module.
    refused: u32,
    /// Declared past what a transaction has: run all the same.
    past: u32,
    /// Quoted at nothing: an input too small to buy an atom.
    for_nothing: u32,
    /// Walks of more than one turn, and the most turns of one.
    walked: u32,
    most_turns: u16,
}

/// **Runs the ladder in `mode` on every recorded pool, each way**, and
/// holds each swap the module quotes: paid to the atom, the fee the
/// program's, the limit the request's, no more burnt than declared.
fn ladder(mode: Mode) -> (Ladder, u64, f64) {
    let mut tally = Ladder::default();
    // How far over its burn a leg declares, at most: in units, and as a
    // share of the burn.
    let (mut over_most, mut over_share) = (0u64, 0f64);
    let limit_code = match mode {
        Mode::ExactIn => TOO_LITTLE_PAID,
        Mode::ExactOut => TOO_MUCH_TAKEN,
    };
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for amount in LADDER {
                    let what = format!("{name}: {mode:?} {amount} of {input}");
                    let quoted = match quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST) {
                        Ok(quoted) => quoted,
                        Err(refusal) => {
                            assert_eq!(refusal, Refusal::NoDepth, "{what}");
                            tally.refused += 1;
                            continue;
                        }
                    };
                    let mut bench = fresh.clone();
                    let req = request_of(&bench, &*pool, &input, amount, mode, &quoted);
                    let (takes, pays) = (req.amount_in, req.amount_out);
                    let sent = swap(&mut bench, &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                    let within = sent.limit(&*pool, &req);
                    let ran = sent
                        .ran()
                        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
                    match within {
                        Ok(_) => holds(&bench, &case, &*pool, &req, &ran, (takes, pays))
                            .unwrap_or_else(|why| panic!("{what}: {why}")),
                        Err(declared) => {
                            // The model's refusal, with its margin: the
                            // program has the compute for it.
                            assert!(declared > COMPUTE_UNITS_MOST, "{what}: {declared}");
                            moves_what_the_leg_says(
                                &bench,
                                &case,
                                &*pool,
                                &req,
                                &ran,
                                (takes, pays),
                            )
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                            tally.past += 1;
                        }
                    }
                    assert_eq!(moved(&ran), (takes, pays), "{what}: given, received");
                    assert_eq!(ran.leg.payer_rent, 0, "{what}: the venue charges no rent");
                    assert!(ran.leg.before.is_empty(), "{what}: nothing runs first");
                    the_fee_is_the_programs(
                        &what,
                        &bench,
                        &*pool,
                        &input,
                        &state(&fresh, &pool.key()),
                        &quoted,
                        &ran,
                    );
                    let over =
                        declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{what}: {why}"));
                    over_most = over_most.max(over);
                    over_share = over_share.max(over as f64 / ran.leg_units() as f64);
                    // One atom more than the quote is not paid, and one
                    // less than it takes is not enough.
                    one_atom_short(&fresh, &*pool, &req, limit_code)
                        .unwrap_or_else(|why| panic!("{what}: one atom short: {why}"));
                    // The pool's descriptor and what its quotes and legs
                    // do are one story: asked of a swap that pays.
                    if mode == Mode::ExactIn && quoted.amount > 0 {
                        check::descriptor(
                            &MODULE,
                            &*pool,
                            &req,
                            &wallet(WALLETS - 1),
                            &fresh.chain(),
                            &fresh.clock(),
                        )
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    }
                    println!(
                        "{what}: {} for {}, fee {}, {} turns, leg declared {} and burnt {}",
                        takes,
                        pays,
                        quoted.fee_amount,
                        quoted.walk_steps.map_or("?".into(), |n| n.to_string()),
                        ran.leg.compute_units,
                        ran.leg_units()
                    );
                    let turns = quoted.walk_steps.expect("a walk says its turns");
                    tally.ran += 1;
                    tally.for_nothing += u32::from(quoted.amount == 0);
                    tally.walked += u32::from(turns > 1);
                    tally.most_turns = tally.most_turns.max(turns);
                }
            }
        }
    }
    println!("{tally:?}; a leg declares at most {over_most} units and {over_share:.3} of its burn over it");
    (tally, over_most, over_share)
}

/// **A swap pays what the module quoted, to the atom**, each way on every
/// recorded pool, from an atom to more than the pool holds: under a fixed
/// and an adaptive fee, across mints that withhold on a transfer, through
/// tick arrays of both layouts and through arrays the chain does not
/// have. An input too small to buy an atom is quoted at nothing, and the
/// program runs it for nothing.
#[test]
fn an_exact_in_pays_what_the_module_quoted_to_the_atom() {
    let (tally, over_most, over_share) = ladder(Mode::ExactIn);
    assert_eq!(
        tally,
        Ladder {
            ran: 125,
            refused: 55,
            past: 2,
            for_nothing: 19,
            walked: 26,
            most_turns: 125,
        }
    );
    // What a leg declares is never under the burn (`ladder` holds it on
    // every swap), and over it by this much at most: in units, on the
    // walk of 125 turns under an adaptive fee, and as a share of the
    // burn, on a swap of dust.
    assert_eq!(over_most, 281_963);
    assert!(over_share < 0.63, "{over_share}");
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, and pays exactly the output, each way on every recorded pool.
#[test]
fn an_exact_out_takes_what_the_module_quoted_to_the_atom() {
    let (tally, over_most, over_share) = ladder(Mode::ExactOut);
    assert_eq!(
        tally,
        Ladder {
            ran: 116,
            refused: 64,
            past: 0,
            for_nothing: 0,
            walked: 25,
            most_turns: 90,
        }
    );
    assert_eq!(over_most, 258_363);
    assert!(over_share < 0.56, "{over_share}");
}

/// **What the module refuses, the program refuses**: an amount the module
/// says the pool cannot fill is sent all the same, and the program
/// refuses it with an error of its own: a swap that walks past the tick
/// arrays its instruction names, with the input pinned (asked for one
/// atom of output) and with the output pinned (allowed any input); a
/// pinned output the pool cannot deliver whole before the scale ends; and
/// an input of which the mint withholds every atom.
///
/// Where the program gets that far. On the densest pools the largest
/// amounts walk more turns than a transaction has compute for: the leg
/// is declared at the most there is, the program runs out before it
/// reaches the end of its arrays, and what it would have answered is not
/// shown. They are counted apart: the meter running out is no refusal of
/// the amount.
#[test]
fn what_the_module_refuses_the_program_refuses() {
    let (mut both, mut not_filled, mut nothing, mut out_of_compute) = (0, 0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for amount in LADDER {
                        let what = format!("{name}: {mode:?} {amount} of {input}");
                        match quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST) {
                            Ok(_) => continue,
                            Err(Refusal::NoDepth) => {}
                            Err(other) => panic!("{what}: {other}"),
                        }
                        let mut bench = fresh.clone();
                        let req = match mode {
                            Mode::ExactIn => request(&bench, &*pool, &input, amount, 1, mode),
                            // Any input the trader has: the ceiling is
                            // not why it is refused.
                            Mode::ExactOut => {
                                request(&bench, &*pool, &input, u64::MAX / 4, amount, mode)
                            }
                        };
                        let sent = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                        let why = match sent.outcome {
                            Err(why) => why,
                            Ok(outcome) => panic!(
                                "{what}: the module refuses and the program paid {}",
                                outcome.token_delta(&sent.leg.destination)
                            ),
                        };
                        if is_the_venues(&why, &PROGRAM, NOT_FILLED) {
                            // The arrays end with the scale: the program
                            // would deliver a part, and a pinned output is
                            // delivered whole or not at all.
                            assert_eq!(mode, Mode::ExactOut, "{what}");
                            not_filled += 1;
                        } else if is_the_venues(&why, &PROGRAM, NOTHING_TO_TRADE) {
                            // An atom of a mint that withholds it whole:
                            // nothing reaches the pool.
                            assert_eq!((mode, amount), (Mode::ExactIn, 1), "{what}");
                            nothing += 1;
                        } else if is_an_error_of(&why, &PROGRAM) {
                            assert!(
                                is_the_venues(&why, &PROGRAM, PAST_THE_ARRAYS),
                                "{what}: {why}"
                            );
                            both += 1;
                        } else {
                            // Not the program's word: the runtime's, at
                            // the most compute a transaction has.
                            assert_eq!(
                                why,
                                format!(
                                    "InstructionError(3, ProgramFailedToComplete) | Program {PROGRAM} \
                                     failed: exceeded CUs meter at BPF instruction"
                                ),
                                "{what}"
                            );
                            assert_eq!(sent.leg.compute_units, COMPUTE_UNITS_MOST, "{what}");
                            println!(
                                "{what}: refused by the module; the program ran out of compute"
                            );
                            out_of_compute += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        (both, not_filled, nothing, out_of_compute),
        (105, 9, 2, 3),
        "refused by both past the arrays, at the end of the scale, for an input of which \
         nothing arrives; refused by the module where the program runs out of compute first"
    );
}

/// One swap of `amount` of `input` in `mode` at its quote on `bench`, for
/// the request `edit` makes of it: run alone where `alone`, beside the
/// creation of its token accounts elsewhere, and held to every point, to
/// its fee and to its limit. `None` where the module has no quote.
#[allow(clippy::too_many_arguments)]
fn held_at_its_quote(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
    alone: bool,
    edit: impl FnOnce(&mut LegReq),
) -> Option<(LegReq, Quoted, Ran)> {
    let quoted = quote(bench, pool, input, amount, mode, Walk::WIDEST).ok()?;
    let mut req = request_of(bench, pool, input, amount, mode, &quoted);
    edit(&mut req);
    let was = state(bench, &pool.key());
    let code = match mode {
        Mode::ExactIn => TOO_LITTLE_PAID,
        Mode::ExactOut => TOO_MUCH_TAKEN,
    };
    // At its quote, asked one atom more, it is refused: whatever slippage
    // the request itself carries.
    let at_quote = LegReq {
        slippage_bps: 0,
        ..req
    };
    one_atom_short(bench, pool, &at_quote, code)
        .unwrap_or_else(|why| panic!("{what}: one atom short: {why}"));
    let sent = if alone {
        swap_alone(bench, pool, &req)
    } else {
        swap(bench, pool, &req)
    };
    let ran = sent
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    holds(
        bench,
        case,
        pool,
        &req,
        &ran,
        (req.amount_in, req.amount_out),
    )
    .unwrap_or_else(|why| panic!("{what}: {why}"));
    declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(moved(&ran), (req.amount_in, req.amount_out), "{what}");
    the_fee_is_the_programs(what, bench, pool, input, &was, &quoted, &ran);
    Some((req, quoted, ran))
}

/// **A minimum of zero is the request's**: the program runs a swap whose
/// minimum is zero, each way on every pool, and the leg writes the zero
/// where the program reads it.
#[test]
fn the_program_runs_a_swap_at_a_minimum_of_zero() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                let what = format!("{name}: {input} at any price");
                let mut bench = fresh.clone();
                let Some((req, _, ran)) = held_at_its_quote(
                    &what,
                    &case,
                    &mut bench,
                    &*pool,
                    &input,
                    10_000_000,
                    Mode::ExactIn,
                    false,
                    |req| req.slippage_bps = 10_000,
                ) else {
                    continue;
                };
                assert_eq!(req.min_out(), 0, "{what}");
                assert_eq!(ran.leg.swap.data[16..24], 0u64.to_le_bytes(), "{what}");
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 20, "swaps run at a minimum of zero");
}

/// **A leg for another wallet pays that wallet**, each way on every pool
/// and in each mode: one of the bench's other wallets, whose token
/// accounts the cases account for. The trader's own account of the output
/// receives nothing.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut ran_all = 0;
    let another = wallet(WALLETS - 1);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let what = format!("{name}: {mode:?} of {input} for another wallet");
                    assert!(
                        MODULE.info().pays_another_wallet(&pool.pair(), &input),
                        "{what}: the venue pays any token account"
                    );
                    let mut bench = fresh.clone();
                    // The trader has an account of the output too, with
                    // something in it: it must not be the one that is paid.
                    let out = pool.pair().other(&input).unwrap();
                    let trader = bench.trader;
                    let own = bench
                        .fund(&trader, &out.mint, &out.token_program, 77)
                        .unwrap();
                    let Some((req, _, ran)) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        &input,
                        10_000_000,
                        mode,
                        false,
                        |req| req.recipient = another,
                    ) else {
                        continue;
                    };
                    assert_eq!(
                        unaccounted(&case, &fresh, names(&ran.leg)),
                        [],
                        "{what}: named"
                    );
                    let paid = ran.outcome.tokens[&ran.leg.destination]
                        .1
                        .unwrap_or_else(|| panic!("{what}: the destination is no token account"));
                    assert_eq!(paid.owner, another, "{what}: whose account was paid");
                    assert_eq!(paid.amount, req.amount_out, "{what}: what it was paid");
                    assert_ne!(ran.leg.destination, own, "{what}");
                    assert_eq!(
                        bench
                            .account(&own)
                            .map(|account| account.data[64..72].to_vec()),
                        Some(77u64.to_le_bytes().to_vec()),
                        "{what}: the trader's own account of the output"
                    );
                    ran_all += 1;
                }
            }
        }
    }
    assert_eq!(ran_all, 40, "swaps for another wallet");
}

/// **Another wallet pays**: the fee and the token account are the
/// payer's, the amounts the trader's, who signs and is not written. The
/// venue charges nothing besides the swap.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let what = format!("{name}: {mode:?} of {input}, another wallet paying");
                    let mut bench = fresh.clone();
                    bench.payer = wallet(1);
                    let Some((req, _, ran)) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        &input,
                        10_000_000,
                        mode,
                        false,
                        |_| {},
                    ) else {
                        continue;
                    };
                    assert_ne!(req.payer, req.trader);
                    assert_eq!(ran.outcome.signers, [bench.payer, bench.trader], "{what}");
                    assert_eq!(ran.outcome.lamport_delta(&bench.trader), 0, "{what}");
                    assert_eq!((ran.leg.payer_rent, ran.leg.before.len()), (0, 0), "{what}");
                    // The trader signs and is not written: the message
                    // names it read-only, and the program runs.
                    let trader = ran
                        .leg
                        .swap
                        .accounts
                        .iter()
                        .find(|meta| meta.pubkey == bench.trader)
                        .unwrap();
                    assert!(trader.is_signer && !trader.is_writable, "{what}");
                    ran_all += 1;
                }
            }
        }
    }
    assert_eq!(ran_all, 40, "swaps another wallet paid for");
}

/// **The leg alone**: sent with nothing beside it, where its token
/// accounts are there already, the swap runs and pays the quote, each way
/// on every pool and in each mode. A message marks an account writable
/// where any instruction does, so beside the creation of its token
/// accounts a leg that named one of them read-only would run all the
/// same: here the flags are the leg's own.
///
/// And they are the ones the program needs, no more: the same leg with
/// any one of its writable accounts named read-only is refused, but the
/// oracle's address under `swap` on a pool without an adaptive fee, which
/// the leg names read-only already.
#[test]
fn a_leg_sent_alone_runs_and_names_writable_what_the_program_writes() {
    let (mut ran_all, mut refused_read_only, mut oracle_read_only) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let what = format!("{name}: {mode:?} of {input}, alone");
                    let mut bench = fresh.clone();
                    let Some((req, _, ran)) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        &input,
                        10_000_000,
                        mode,
                        true,
                        |_| {},
                    ) else {
                        continue;
                    };
                    assert_eq!(ran.created(), 0, "{what}");
                    ran_all += 1;
                    if mode == Mode::ExactOut {
                        continue;
                    }
                    // Each account the leg names writable, named
                    // read-only: the program refuses.
                    let adaptive = fresh
                        .account(&program::oracle(&pool.key()).unwrap().0)
                        .is_some();
                    for at in 0..ran.leg.swap.accounts.len() {
                        if !ran.leg.swap.accounts[at].is_writable {
                            continue;
                        }
                        let mut bench = fresh.clone();
                        let trader = bench.trader;
                        let side = pool.pair().side(&input).unwrap();
                        bench
                            .fund(&trader, &side.mint, &side.token_program, req.amount_in)
                            .unwrap();
                        let first = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                        bench.create_token_accounts(&first).unwrap();
                        let mut leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                        let key = leg.swap.accounts[at].pubkey;
                        // An address the instruction names twice is
                        // writable while either says so.
                        for meta in leg
                            .swap
                            .accounts
                            .iter_mut()
                            .filter(|meta| meta.pubkey == key)
                        {
                            meta.is_writable = false;
                        }
                        let why = match bench.run_alone(&leg) {
                            Err(why) => why,
                            Ok(_) => panic!(
                                "{what}: account {at} ({key}) read-only, and the program ran"
                            ),
                        };
                        assert!(
                            is_the_venues(&why, &PROGRAM, NOT_WRITABLE)
                                || is_the_venues(&why, &PROGRAM, NOT_MUTABLE),
                            "{what}: account {at} read-only: {why}"
                        );
                        refused_read_only += 1;
                    }
                    // The oracle's address under `swap`: read-only where
                    // the pool has no adaptive fee, and the swap ran.
                    let oracle = ran.leg.swap.accounts.last().unwrap();
                    assert_eq!(
                        oracle.pubkey,
                        program::oracle(&pool.key()).unwrap().0,
                        "{what}"
                    );
                    let v2 = ran.leg.swap.accounts.len() == 15;
                    assert_eq!(
                        oracle.is_writable,
                        adaptive || v2,
                        "{what}: the oracle's flag"
                    );
                    oracle_read_only += u32::from(!oracle.is_writable);
                }
            }
        }
    }
    assert_eq!(
        (ran_all, refused_read_only, oracle_read_only),
        (40, 170, 10),
        "legs run alone, refused with an account read-only, run with the oracle read-only"
    );
}

/// **The leg's input is where it says**: another amount written at
/// `amount_in_at` is the amount traded, and the quote of that amount is
/// paid, each way on every pool.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_swapped() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for (built_for, written) in [(10_000_000u64, 3_333_333u64), (1_000_000, 4_000_000)]
                {
                    let what = format!("{name}: {written} of {input} written over {built_for}");
                    let (Ok(first), Ok(other)) = (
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
                    let mut req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
                    // Declared from the turns of the larger walk.
                    req.walk_steps = first.walk_steps.max(other.walk_steps);
                    let ran = with_input(&mut bench, &*pool, &req, written)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    holds(&bench, &case, &*pool, &req, &ran, (written, other.amount))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    declared_over_burnt(&ran).unwrap_or_else(|why| panic!("{what}: {why}"));
                    assert_eq!(moved(&ran), (written, other.amount), "{what}");
                    the_fee_is_the_programs(
                        &what,
                        &bench,
                        &*pool,
                        &input,
                        &state(&fresh, &pool.key()),
                        &other,
                        &ran,
                    );
                    ran_all += 1;
                }
            }
        }
    }
    assert_eq!(ran_all, 40, "legs run with another input");
}

/// **The programs of the cases are the builds the module says it was
/// proved against, and the module names no other**; and their images on
/// chain are as long as the module and `dad-tx` declare them: a caller
/// declares the bytes a transaction loads from those numbers.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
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
    assert_eq!(images, 50, "images held to the chain's");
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

/// **A pool's address is the one its own account derives**: the config it
/// names, its two mints and the index of its fee tier, with the bump it
/// keeps; and its oracle and its tick arrays are where the module derives
/// them, on every recorded pool. A coin alone does not find a pool: the
/// config and the fee tier are part of its address.
#[test]
fn a_pool_is_at_the_address_its_account_derives() {
    let (mut pools_held, mut arrays_held, mut oracles_held) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let key = pool.key();
            let data = fresh.account(&key).unwrap().data;
            let state = PoolState::decode(&data).unwrap();
            let (derived, bump) = program::whirlpool(
                &state.whirlpools_config,
                &state.token_mint_a,
                &state.token_mint_b,
                state.fee_tier_index,
            )
            .unwrap();
            assert_eq!(
                (derived, bump),
                (key, data[40]),
                "{name}: the pool's address and bump"
            );
            assert!(MODULE.derive(&state.token_mint_a).is_empty(), "{name}");
            pools_held += 1;
            // Every account of the case that names this pool is at the
            // address the module derives for it.
            for (address, account) in &case.accounts {
                if account.owner != PROGRAM || *address == key {
                    continue;
                }
                if let Some(array) = TickArray::decode(&account.data) {
                    assert_eq!(array.whirlpool, key, "{name}: {address}");
                    assert_eq!(
                        program::tick_array(&key, array.start_tick).map(|(key, _)| key),
                        Some(*address),
                        "{name}: the array of {}",
                        array.start_tick
                    );
                    arrays_held += 1;
                } else {
                    let oracle = Oracle::decode(&account.data)
                        .unwrap_or_else(|| panic!("{name}: {address} is neither"));
                    assert_eq!(oracle.whirlpool, key, "{name}");
                    assert_eq!(program::oracle(&key).map(|(key, _)| key), Some(*address));
                    oracles_held += 1;
                }
            }
        }
    }
    assert_eq!(
        (pools_held, arrays_held, oracles_held),
        (10, 39, 5),
        "pools, tick arrays and oracles at their derived addresses"
    );
}

// --- the arrays of a walk -----------------------------------------------------------

/// The tick arrays among the three places of a leg's instruction: how
/// many different addresses they name.
fn arrays_named(ran_leg: &dad_venue::Leg) -> usize {
    let accounts = &ran_leg.swap.accounts;
    let first = accounts.len() - 4;
    let mut keys: Vec<Address> = accounts[first..first + 3]
        .iter()
        .map(|m| m.pubkey)
        .collect();
    keys.sort();
    keys.dedup();
    keys.len()
}

/// **A quote walks the arrays its leg names, and no more.** Asked for one
/// array, or two, the quote stops where the leg's instruction does: the
/// same number where the swap ends inside them, with the leg naming that
/// many (its last one again in the places left); and past them no quote,
/// where the program refuses the swap for the arrays it was not given.
/// The same where the caller does not hold the second array: the quote
/// names it, and the leg names the first alone.
#[test]
fn a_quote_walks_the_arrays_the_leg_names_and_no_more() {
    let (mut same, mut both, mut not_held) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            for input in mints(&*pool) {
                for narrow in [Walk(1), Walk(2)] {
                    let many = usize::from(narrow.0);
                    assert!(
                        pool.reads(&input, narrow, &fresh.chain()).len()
                            <= pool.reads(&input, Walk::WIDEST, &fresh.chain()).len(),
                        "{name}"
                    );
                    for amount in LADDER {
                        let what = format!("{name}: {amount} of {input} on {many} arrays");
                        let Ok(wide) =
                            quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        else {
                            continue;
                        };
                        let mut bench = fresh.clone();
                        match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, narrow) {
                            Ok(quoted) => {
                                assert_eq!(quoted, wide, "{what}");
                                let mut req = request_of(
                                    &bench,
                                    &*pool,
                                    &input,
                                    amount,
                                    Mode::ExactIn,
                                    &quoted,
                                );
                                req.walk = narrow;
                                one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
                                    .unwrap_or_else(|why| panic!("{what}: one atom more: {why}"));
                                let sent = swap(&mut bench, &*pool, &req)
                                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                                let within = sent.limit(&*pool, &req).is_ok();
                                let ran = sent.ran().unwrap_or_else(|why| panic!("{what}: {why}"));
                                if within {
                                    holds(
                                        &bench,
                                        &case,
                                        &*pool,
                                        &req,
                                        &ran,
                                        (amount, quoted.amount),
                                    )
                                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                                }
                                declared_over_burnt(&ran)
                                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                                assert_eq!(moved(&ran), (amount, quoted.amount), "{what}");
                                assert!(arrays_named(&ran.leg) <= many, "{what}");
                                same += 1;
                            }
                            Err(Refusal::NoDepth) => {
                                let mut req =
                                    request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                                req.walk = narrow;
                                let sent = swap(&mut bench, &*pool, &req)
                                    .unwrap_or_else(|decline| panic!("{what}: {decline}"));
                                assert!(arrays_named(&sent.leg) <= many, "{what}");
                                let why = sent
                                    .outcome
                                    .err()
                                    .unwrap_or_else(|| panic!("{what}: the program filled it"));
                                assert!(
                                    is_the_venues(&why, &PROGRAM, PAST_THE_ARRAYS),
                                    "{what}: {why}"
                                );
                                both += 1;
                            }
                            Err(other) => panic!("{what}: {other}"),
                        }
                    }
                }
                // The second array not held: a swap that ends in the first
                // is quoted as ever, and one that needs the second is
                // refused with its address.
                let keys = pool.reads(&input, Walk::WIDEST, &fresh.chain());
                // Three keys besides the oracle's address, which a quote
                // reads on a pool of an adaptive tier alone.
                let tier = state(&fresh, &pool.key());
                let oracle = usize::from(tier.fee_tier_index != tier.tick_spacing);
                let Some(second) = keys
                    .iter()
                    .rev()
                    .nth(1)
                    .filter(|_| keys.len() - oracle >= 3)
                else {
                    continue;
                };
                let without = dad_conformance::bench::Without(fresh.chain(), *second);
                for amount in LADDER {
                    let what = format!("{name}: {amount} of {input} without the second array");
                    let ask = |accounts: &dyn dad_venue::Accounts, walk: Walk| {
                        pool.quote(&dad_venue::Query {
                            accounts,
                            clock: &fresh.clock(),
                            input,
                            amount,
                            mode: Mode::ExactIn,
                            walk,
                        })
                    };
                    match (ask(&without, Walk::WIDEST), ask(&fresh.chain(), Walk(1))) {
                        (Ok(held), Ok(one)) => assert_eq!(held, one, "{what}"),
                        (Err(Refusal::NotHeld(key)), Err(Refusal::NoDepth)) => {
                            assert_eq!(key, *second, "{what}");
                            not_held += 1;
                        }
                        (Err(Refusal::NoDepth), Err(Refusal::NoDepth)) => {}
                        other => panic!("{what}: {other:?}"),
                    }
                    let req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
                    let leg = pool.leg(&req, &without, &fresh.clock()).unwrap();
                    assert_eq!(
                        arrays_named(&leg),
                        1,
                        "{what}: the leg names the first alone"
                    );
                }
            }
        }
    }
    println!("{same} as on all, {both} refused by both, {not_held} named the array not held");
    assert_eq!(
        (same, both, not_held),
        (239, 11, 61),
        "the same, refused by both, not held"
    );
}

/// **At the end of the scale the program fills what it can.** The pool
/// that spans the whole scale is asked for more than it has, with the
/// vaults filled so that only the price stops it.
///
/// - The input pinned: the module has no quote, and the program runs the
///   swap, takes less than it was given and pays what the pool had: not
///   the swap that was asked.
/// - The output pinned: the module has no quote, and the program refuses
///   (`PartialFillError`), because the leg writes no price limit. With
///   the limit a caller might write, the end of the scale itself, the
///   program runs the same swap and delivers less than the output it was
///   pinned at.
#[test]
fn at_the_end_of_the_scale_the_program_fills_a_part_and_the_module_has_no_quote() {
    let (case, fresh, pool) = case("splash");
    let mut partial = 0;
    for input in mints(&*pool) {
        let a_to_b = input == pool.pair().base.mint;
        let what = format!("splash: {input}");
        let mut bench = fresh.clone();
        fill_vaults(&mut bench, &pool.key());
        // The largest input a token account can give.
        let amount = u64::MAX / 4;
        assert_eq!(
            quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST),
            Err(Refusal::NoDepth),
            "{what}"
        );
        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
        let mut run = bench.clone();
        let ran = swap(&mut run, &*pool, &req)
            .unwrap()
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let (gave, got) = moved(&ran);
        assert!(gave < amount && got > 0, "{what}: gave {gave}, got {got}");
        let after = state(&run, &pool.key());
        assert_eq!(
            after.sqrt_price,
            if a_to_b {
                tick::MIN_SQRT_PRICE
            } else {
                tick::MAX_SQRT_PRICE
            },
            "{what}: the pool is at the end of its scale"
        );
        moves_what_the_leg_says(&run, &case, &*pool, &req, &ran, (gave, got))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        // What it took is what a quote of that amount pays, to the atom:
        // the depth to the end of the scale.
        let whole = quote(&bench, &*pool, &input, gave, Mode::ExactIn, Walk::WIDEST).unwrap();
        assert_eq!(
            whole.amount, got,
            "{what}: the depth to the end of the scale"
        );
        assert_eq!(
            quote(
                &bench,
                &*pool,
                &input,
                gave + 1,
                Mode::ExactIn,
                Walk::WIDEST
            ),
            Err(Refusal::NoDepth),
            "{what}: an atom more"
        );
        // From there the pool trades that way no more: refused by both.
        let pool_after = open(&run, &pool.key());
        assert_eq!(
            quote(
                &run,
                &*pool_after,
                &input,
                1_000,
                Mode::ExactIn,
                Walk::WIDEST
            ),
            Err(Refusal::NoDepth),
            "{what}: at the end"
        );
        let stuck = request(&run, &*pool_after, &input, 1_000, 0, Mode::ExactIn);
        let leg = pool_after.leg(&stuck, &run.chain(), &run.clock()).unwrap();
        venue_refuses(&run, &*pool_after, &stuck, &leg, AT_THE_END)
            .unwrap_or_else(|why| panic!("{what}: at the end: {why}"));

        // The output pinned at one atom more than the pool pays out.
        let out = got + 1;
        assert_eq!(
            quote(&bench, &*pool, &input, out, Mode::ExactOut, Walk::WIDEST),
            Err(Refusal::NoDepth),
            "{what}: pinned"
        );
        let pinned = request(&bench, &*pool, &input, amount, out, Mode::ExactOut);
        let leg = pool.leg(&pinned, &bench.chain(), &bench.clock()).unwrap();
        assert_eq!(leg.swap.data[24..40], [0u8; 16], "{what}: no price limit");
        venue_refuses(&bench, &*pool, &pinned, &leg, NOT_FILLED)
            .unwrap_or_else(|why| panic!("{what}: pinned: {why}"));
        // The same leg with the end of the scale written as its limit.
        let mut limited = leg.clone();
        let limit = if a_to_b {
            tick::MIN_SQRT_PRICE
        } else {
            tick::MAX_SQRT_PRICE
        };
        limited.swap.data[24..40].copy_from_slice(&limit.to_le_bytes());
        let mut run = bench.clone();
        let trader = run.trader;
        let side = pool.pair().side(&input).unwrap();
        run.fund(&trader, &side.mint, &side.token_program, amount)
            .unwrap();
        let outcome = run
            .run(&limited)
            .unwrap_or_else(|why| panic!("{what}: limited: {why}"));
        let delivered = outcome.token_delta(&limited.destination) as u64;
        assert_eq!(
            delivered, got,
            "{what}: under a limit the pinned output is not delivered whole"
        );
        assert!(delivered < out, "{what}");
        partial += 1;
    }
    assert_eq!(partial, 2, "directions filled in part");
}

// --- a pool that does not trade ---------------------------------------------------

/// **A pool that does not trade now is refused by both.** The states are
/// written on the recorded pool with an adaptive fee: its oracle says
/// trading starts after the clock; the clock is behind the pool's last
/// update; the clock is behind the oracle's. The module says why and
/// builds no leg, and the program refuses the leg built on the pool as it
/// was recorded, with its own error, each way.
#[test]
fn a_pool_that_does_not_trade_is_refused_by_both() {
    let (_, fresh, pool) = case("adaptive");
    let key = pool.key();
    let (oracle, _) = program::oracle(&key).unwrap();
    let now = fresh.clock().unix_timestamp as u64;
    let mut both = 0;
    for (label, code, inactive, write) in [
        (
            "trading starts a second after the clock",
            NOT_ENABLED,
            true,
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &oracle, |d| {
                    d[40..48].copy_from_slice(&(now + 1).to_le_bytes())
                });
            }) as Box<dyn Fn(&mut Bench)>,
        ),
        (
            "the pool was last updated a second after the clock",
            CLOCK_BEHIND,
            false,
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &key, |d| {
                    d[261..269].copy_from_slice(&(now + 1).to_le_bytes())
                });
            }),
        ),
        (
            "the oracle's references moved a second after the clock",
            CLOCK_BEHIND,
            false,
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &oracle, |d| {
                    d[82..90].copy_from_slice(&(now + 1).to_le_bytes())
                });
            }),
        ),
        (
            "the oracle's last major swap is a second after the clock",
            CLOCK_BEHIND,
            false,
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &oracle, |d| {
                    d[90..98].copy_from_slice(&(now + 1).to_le_bytes())
                });
            }),
        ),
    ] {
        for input in mints(&*pool) {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("adaptive, {label}: {mode:?} of {input}");
                let amount = 1_000_000;
                let quoted = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST).unwrap();
                let req = request_of(&fresh, &*pool, &input, amount, mode, &quoted);
                let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                let mut bench = fresh.clone();
                write(&mut bench);
                let written = open(&bench, &key);
                let refusal =
                    quote(&bench, &*written, &input, amount, mode, Walk::WIDEST).unwrap_err();
                assert_eq!(
                    matches!(refusal, Refusal::Inactive(_)),
                    inactive,
                    "{what}: {refusal}"
                );
                assert!(
                    matches!(refusal, Refusal::Inactive(_) | Refusal::Degenerate(_)),
                    "{what}: {refusal}"
                );
                assert!(
                    matches!(
                        written.leg(&req, &bench.chain(), &bench.clock()),
                        Err(Decline::Layout(_))
                    ),
                    "{what}: a leg"
                );
                venue_refuses(&bench, &*pool, &req, &leg, code)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                both += 1;
            }
        }
        // At the second itself the pool trades: the quote is paid.
        let mut bench = fresh.clone();
        write(&mut bench);
        bench.advance(1);
        let written = open(&bench, &key);
        let input = mints(&*pool)[0];
        let quoted = quote(
            &bench,
            &*written,
            &input,
            1_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_or_else(|refusal| panic!("{label}, a second later: {refusal}"));
        let req = request_of(&bench, &*written, &input, 1_000_000, Mode::ExactIn, &quoted);
        let ran = swap(&mut bench, &*written, &req).unwrap().ran().unwrap();
        assert_eq!(
            moved(&ran),
            (1_000_000, quoted.amount),
            "{label}, a second later"
        );
    }
    assert_eq!(both, 16, "refused by both");
}

// --- what the module refuses on a written state, and what it prices -----------------

/// Whose refusal a proof expects of the program.
#[derive(Debug, Clone, Copy)]
enum By {
    /// The venue's own error, by its number.
    Venue(u32),
    /// A token program's own error, by the program and its number.
    Token(Address, u32),
    /// The venue's program stops without a word of its own: it panics.
    Panic,
}

/// **The module has no quote on `written`, and the program refuses there
/// the leg the module built at its quote on `fresh`**, where the state
/// was as recorded. Answers the module's refusal.
#[allow(clippy::too_many_arguments)]
fn refused_by_both(
    what: &str,
    fresh: &Bench,
    written: &Bench,
    key: &Address,
    input: &Address,
    amount: u64,
    mode: Mode,
    by: By,
) -> Refusal {
    let pool = open(fresh, key);
    let quoted = quote(fresh, &*pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: as recorded: {refusal}"));
    let req = request_of(fresh, &*pool, input, amount, mode, &quoted);
    let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
    // The module, on the written state: no pool, or no quote and no leg.
    let refusal = match MODULE.open(&Candidate::account(*key), &written.chain()) {
        Err(refusal) => refusal,
        Ok(pool) => {
            let refusal = quote(written, &*pool, input, amount, mode, Walk::WIDEST)
                .err()
                .unwrap_or_else(|| panic!("{what}: the module quotes"));
            assert!(
                pool.leg(&req, &written.chain(), &written.clock()).is_err(),
                "{what}: the module builds a leg"
            );
            refusal
        }
    };
    // The program, on the same state.
    let mut bench = written.clone();
    let side = pool.pair().side(input).unwrap();
    let trader = bench.trader;
    bench
        .fund(&trader, &side.mint, &side.token_program, req.max_in())
        .unwrap_or_else(|why| panic!("{what}: funding: {why}"));
    let why = bench
        .run(&leg)
        .err()
        .unwrap_or_else(|| panic!("{what}: the module refuses ({refusal}) and the program ran"));
    let ok = match by {
        By::Venue(code) => is_the_venues(&why, &PROGRAM, code),
        By::Token(program, code) => is_the_venues(&why, &program, code),
        By::Panic => {
            why.contains("ProgramFailedToComplete")
                && why.contains(&format!("Program {PROGRAM} failed"))
                && !why.contains("exceeded CUs meter")
        }
    };
    assert!(ok, "{what}: expected {by:?}, and the program said: {why}");
    refusal
}

/// **The module quotes on `bench`, a written state, and the program pays
/// the quote there**: one swap each way in each mode, held to every
/// point. Answers how many ran.
fn paid_by_both(what: &str, case: &Case, bench: &Bench, key: &Address, amount: u64) -> u32 {
    let pool = open(bench, key);
    let mut ran = 0;
    for input in mints(&*pool) {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let what = format!("{what}: {mode:?} {amount} of {input}");
            let mut bench = bench.clone();
            held_at_its_quote(
                &what,
                case,
                &mut bench,
                &*pool,
                &input,
                amount,
                mode,
                false,
                |_| {},
            )
            .unwrap_or_else(|| panic!("{what}: no quote"));
            // The pool the swap left is the pool the program left:
            // opened again from the one held, it answers as one opened
            // from nothing.
            let again = pool
                .reopen(&bench.chain())
                .expect("the module opens a pool again")
                .unwrap_or_else(|refusal| panic!("{what}: opened again: {refusal}"));
            let opened = open(&bench, key);
            for (input, amount) in mints(&*pool).into_iter().zip([amount, amount / 3 + 1]) {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    assert_eq!(
                        quote(&bench, &*again, &input, amount, mode, Walk::WIDEST),
                        quote(&bench, &*opened, &input, amount, mode, Walk::WIDEST),
                        "{what}: opened again"
                    );
                }
            }
            ran += 1;
        }
    }
    ran
}

/// Where the value of the mint's extension of `kind` starts in its
/// account.
fn extension_at(bench: &Bench, mint: &Address, kind: u16) -> usize {
    let data = bench.account(mint).unwrap().data;
    let mut at = 166;
    loop {
        let found = u16::from_le_bytes([data[at], data[at + 1]]);
        let len = usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
        assert_ne!(found, 0, "{mint}: no extension {kind}");
        if found == kind {
            return at + 4;
        }
        at += 4 + len;
    }
}

/// **A mint the module cannot price is refused by both.** The states are
/// written on the recorded pool with a mint under Token-2022 that carries
/// the extensions and uses none: the mint paused; the mint calling a
/// program on every transfer; the mint made non-transferable. The module
/// says the pool does not trade, or that it does not price the mint, and
/// the program, or the token program it calls, refuses the leg built on
/// the pool as recorded.
#[test]
fn a_mint_the_module_cannot_price_is_refused_by_both() {
    let (_, fresh, pool) = case("token-2022");
    let key = pool.key();
    let mint = pool.pair().base.mint;
    assert_eq!(pool.pair().base.token_program, TOKEN_2022_PROGRAM);
    let mut both = 0;
    let paused = extension_at(&fresh, &mint, 26) + 32;
    let hook = extension_at(&fresh, &mint, 14) + 32;
    let vault = state(&fresh, &key).token_vault_a;
    // As recorded: not paused, and no program to call.
    let data = fresh.account(&mint).unwrap().data;
    assert_eq!((data[paused], &data[hook..hook + 32]), (0, &[0u8; 32][..]));
    for (label, by, inactive, write) in [
        (
            "paused",
            By::Token(TOKEN_2022_PROGRAM, 67),
            true,
            Box::new(move |bench: &mut Bench| rewrite(bench, &mint, |d| d[paused] = 1))
                as Box<dyn Fn(&mut Bench)>,
        ),
        (
            "calling a program on transfer",
            By::Venue(NO_HOOK_ACCOUNTS),
            false,
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &mint, |d| {
                    d[hook..hook + 32].copy_from_slice(&[7; 32])
                });
            }),
        ),
        (
            "non-transferable",
            By::Token(TOKEN_2022_PROGRAM, 37),
            false,
            Box::new(move |bench: &mut Bench| {
                // The extension has no value: its type and a length of
                // zero, after the others. A token account of such a mint
                // carries its own, and so does the pool's vault here.
                for (key, kind) in [(mint, 9u8), (vault, 13)] {
                    let mut account = bench.account(&key).unwrap();
                    account.data.extend_from_slice(&[kind, 0, 0, 0]);
                    account.lamports += 1_000_000;
                    bench.svm.set_account(key, account).unwrap();
                }
            }),
        ),
    ] {
        let mut written = fresh.clone();
        write(&mut written);
        for input in mints(&*pool) {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("token-2022, the mint {label}: {mode:?} of {input}");
                let refusal =
                    refused_by_both(&what, &fresh, &written, &key, &input, 1_000_000, mode, by);
                assert_eq!(
                    (
                        matches!(refusal, Refusal::Inactive(_)),
                        matches!(refusal, Refusal::Unsupported(_))
                    ),
                    (inactive, !inactive),
                    "{what}: {refusal}"
                );
                both += 1;
            }
        }
    }
    assert_eq!(both, 12, "refused by both");
}

/// **What is at the address of a tick array, as the program takes it.**
/// States written on recorded pools, each way and in each mode:
///
/// - no account, and an address somebody sent lamports to: an array with
///   no tick initialized, walked by both, the swap paid to the atom;
/// - an account of another program, an array of another pool, bytes of
///   another kind: no array of the pool's, refused by both.
#[test]
fn what_is_at_a_tick_arrays_address_is_taken_as_the_program_takes_it() {
    let (mut paid, mut refused) = (0, 0);
    // The pool whose arrays the chain mostly does not have: lamports
    // sent to the address of the array its price is in.
    let (case_absent, fresh, pool) = case("absent-arrays");
    let key = pool.key();
    let st = state(&fresh, &key);
    let span = tick::array_span(st.tick_spacing);
    let start = st.tick_current.div_euclid(span) * span;
    let (first, _) = program::tick_array(&key, start).unwrap();
    assert!(
        fresh.account(&first).is_none(),
        "the array of the pool's tick is not on chain"
    );
    paid += paid_by_both(
        "absent-arrays, as recorded",
        &case_absent,
        &fresh,
        &key,
        1_000_000,
    );
    let mut sent = fresh.clone();
    sent.svm
        .set_account(
            first,
            Stored {
                lamports: 890_880,
                data: Vec::new(),
                owner: SYSTEM_PROGRAM,
                executable: false,
                rent_epoch: u64::MAX,
            },
        )
        .unwrap();
    paid += paid_by_both(
        "absent-arrays, lamports at the first array",
        &case_absent,
        &sent,
        &key,
        1_000_000,
    );
    // The same numbers either way: the lamports change nothing.
    for input in mints(&*pool) {
        assert_eq!(
            quote(
                &fresh,
                &*pool,
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST
            ),
            quote(
                &sent,
                &*open(&sent, &key),
                &input,
                1_000_000,
                Mode::ExactIn,
                Walk::WIDEST
            ),
        );
    }

    // The stable pool, its arrays fixed and full of ticks: the array its
    // price is in taken off the chain is an array with no tick.
    let (case_stable, fresh, pool) = case("stable");
    let key = pool.key();
    let st = state(&fresh, &key);
    let (first, _) = program::tick_array(&key, 0).unwrap();
    assert_eq!((st.tick_spacing, st.tick_current.div_euclid(88)), (1, 0));
    let mut gone = fresh.clone();
    remove(&mut gone, &first);
    paid += paid_by_both(
        "stable, the first array not on chain",
        &case_stable,
        &gone,
        &key,
        20_000_000_000,
    );
    let with = quote(
        &fresh,
        &*pool,
        &mints(&*pool)[0],
        20_000_000_000,
        Mode::ExactIn,
        Walk::WIDEST,
    );
    let without = quote(
        &gone,
        &*open(&gone, &key),
        &mints(&*pool)[0],
        20_000_000_000,
        Mode::ExactIn,
        Walk::WIDEST,
    );
    assert_ne!(with, without, "the array's ticks mattered");

    // What is no array of the pool's.
    let other_pool = Address::new_from_array([0x33; 32]);
    for (label, by, write) in [
        (
            "of another program",
            By::Venue(NOT_THE_PROGRAMS),
            Box::new(move |bench: &mut Bench| {
                let mut account = bench.account(&first).unwrap();
                account.owner = TOKEN_PROGRAM;
                bench.svm.set_account(first, account).unwrap();
            }) as Box<dyn Fn(&mut Bench)>,
        ),
        (
            "of another pool",
            By::Venue(ANOTHER_POOLS_ARRAY),
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &first, |d| {
                    let at = d.len() - 32;
                    d[at..].copy_from_slice(other_pool.as_ref());
                });
            }),
        ),
        (
            "of another kind",
            By::Venue(ANOTHER_KIND),
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &first, |d| {
                    d[..8].copy_from_slice(&program::account::ORACLE)
                });
            }),
        ),
    ] {
        let mut written = fresh.clone();
        write(&mut written);
        for input in mints(&*pool) {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("stable, the first array {label}: {mode:?} of {input}");
                let refusal =
                    refused_by_both(&what, &fresh, &written, &key, &input, 1_000_000, mode, by);
                assert!(
                    matches!(refusal, Refusal::Degenerate(_)),
                    "{what}: {refusal}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!((paid, refused), (12, 12), "paid by both, refused by both");
}

/// An oracle as a tier of the recorded pools sets one, its references at
/// the pool's own group of ticks and just moved.
fn oracle_for(bench: &Bench, pool: &Address) -> OracleOf {
    let state = state(bench, pool);
    let now = bench.clock().unix_timestamp as u64;
    OracleOf {
        trade_enable: 0,
        filter_period: 30,
        decay_period: 600,
        reduction_factor: 5_000,
        control_factor: 40_000,
        max_accumulator: 350_000,
        group_size: state.tick_spacing,
        major_ticks: state.tick_spacing,
        last_reference_update: now,
        last_major_swap: now,
        volatility_reference: 0,
        reference_group: state.tick_current.div_euclid(i32::from(state.tick_spacing)),
        accumulator: 0,
    }
}

/// **The fee is the oracle's account's to say, as the program reads it.**
/// States written on recorded pools, each way and in each mode:
///
/// - an oracle written for a pool made without one, the pool made again
///   at an adaptive tier as the program makes the pools it writes an
///   oracle for: the fee adapts, by both, and the swap is paid to the atom
///   at a higher fee than before;
/// - the oracle of a pool made with one taken off the chain, and lamports
///   sent to its address: the pool's own rate alone, by both;
/// - an account of another program at the address, bytes of another
///   kind, an oracle of another pool, one cut short: refused by both,
///   the last two by a program that stops without a word of its own.
#[test]
fn the_fee_is_the_oracles_accounts_to_say() {
    let (mut paid, mut refused) = (0, 0);
    let amount = 20_000_000_000;

    // A pool made without an oracle, made again at an adaptive tier and
    // given one.
    let (case_stable, fresh, pool) = case("stable");
    let mut written = fresh.clone();
    let of = oracle_for(&fresh, &pool.key());
    let key = made_adaptive(&mut written, &pool.key());
    write_oracle(&mut written, &key, &of);
    paid += paid_by_both(
        "stable, an oracle written",
        &case_stable,
        &written,
        &key,
        amount,
    );
    for input in mints(&*pool) {
        let flat = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
        let adaptive = quote(
            &written,
            &*open(&written, &key),
            &input,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        assert!(
            adaptive.fee_amount > flat.fee_amount && adaptive.amount < flat.amount,
            "the fee adapts: {flat:?} {adaptive:?}"
        );
    }

    // A pool made with one, without it; and with lamports at its address.
    let (case_adaptive, fresh, pool) = case("adaptive");
    let key = pool.key();
    let (oracle, _) = program::oracle(&key).unwrap();
    let recorded_state = state(&fresh, &key);
    assert_ne!(recorded_state.fee_tier_index, recorded_state.tick_spacing);
    let mut gone = fresh.clone();
    remove(&mut gone, &oracle);
    paid += paid_by_both(
        "adaptive, its oracle not on chain",
        &case_adaptive,
        &gone,
        &key,
        10_000_000,
    );
    let mut sent = fresh.clone();
    let lamports = Stored {
        lamports: 890_880,
        data: Vec::new(),
        owner: SYSTEM_PROGRAM,
        executable: false,
        rent_epoch: u64::MAX,
    };
    sent.svm.set_account(oracle, lamports).unwrap();
    paid += paid_by_both(
        "adaptive, lamports at its oracle",
        &case_adaptive,
        &sent,
        &key,
        10_000_000,
    );
    for input in mints(&*pool) {
        let with = quote(
            &fresh,
            &*pool,
            &input,
            10_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let without = quote(
            &gone,
            &*open(&gone, &key),
            &input,
            10_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        assert!(without.fee_amount < with.fee_amount, "{with:?} {without:?}");
        assert_eq!(
            Ok(without),
            quote(
                &sent,
                &*open(&sent, &key),
                &input,
                10_000_000,
                Mode::ExactIn,
                Walk::WIDEST
            )
        );
        // The pool's own rate on the input: what the input leaves once
        // the price has moved, an atom more than the rate where it rounds.
        let rate = (10_000_000u64 * u64::from(recorded_state.fee_rate)).div_ceil(1_000_000);
        assert!(
            (rate..=rate + 1).contains(&without.fee_amount),
            "{without:?}"
        );
    }

    // What is no oracle of the pool's.
    let other_pool = Address::new_from_array([0x33; 32]);
    for (label, by, write) in [
        (
            "of another program",
            By::Venue(NOT_THE_PROGRAMS),
            Box::new(move |bench: &mut Bench| {
                let mut account = bench.account(&oracle).unwrap();
                account.owner = TOKEN_PROGRAM;
                bench.svm.set_account(oracle, account).unwrap();
            }) as Box<dyn Fn(&mut Bench)>,
        ),
        (
            "of another kind",
            By::Venue(ANOTHER_KIND),
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &oracle, |d| {
                    d[..8].copy_from_slice(&program::account::TICK_ARRAY)
                });
            }),
        ),
        (
            "of another pool",
            By::Panic,
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &oracle, |d| {
                    d[8..40].copy_from_slice(other_pool.as_ref())
                });
            }),
        ),
        (
            "a byte short",
            By::Panic,
            Box::new(move |bench: &mut Bench| {
                rewrite(bench, &oracle, |d| d.truncate(Oracle::LEN - 1))
            }),
        ),
        (
            "with groups of no ticks",
            By::Panic,
            Box::new(move |bench: &mut Bench| rewrite(bench, &oracle, |d| d[62..64].fill(0))),
        ),
    ] {
        let mut written = fresh.clone();
        write(&mut written);
        for input in mints(&*pool) {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let what = format!("adaptive, its oracle {label}: {mode:?} of {input}");
                let refusal =
                    refused_by_both(&what, &fresh, &written, &key, &input, 10_000_000, mode, by);
                assert!(
                    matches!(refusal, Refusal::Degenerate(_)),
                    "{what}: {refusal}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!((paid, refused), (12, 20), "paid by both, refused by both");
}

/// **What the pool's own account says, at its edges.** States written on
/// the recorded stable pool, each paid by both to the atom, each way and
/// in each mode: a rate of nothing and the highest a pool's account
/// holds; no liquidity in range, walked through for nothing to the next
/// tick; the price on an initialized tick, crossed on a turn that trades
/// nothing; the price in the last place of its array, where a swap
/// upward starts in the next one; and an account longer than a pool's,
/// which the program reads as one.
#[test]
fn the_pools_own_account_is_read_at_its_edges() {
    let (case, fresh, pool) = case("stable");
    let key = pool.key();
    let recorded_state = state(&fresh, &key);
    let liquidity = recorded_state.liquidity;
    let mut paid = 0;
    let mut steps = Vec::new();
    for (label, write) in [
        (
            "a rate of nothing",
            Box::new(|bench: &mut Bench, key: &Address| rewrite(bench, key, |d| d[45..47].fill(0)))
                as Box<dyn Fn(&mut Bench, &Address)>,
        ),
        (
            "the highest rate",
            Box::new(|bench: &mut Bench, key: &Address| {
                rewrite(bench, key, |d| d[45..47].fill(0xFF))
            }),
        ),
        (
            // Two ranges written, and the price between them: liquidity
            // from tick 2 to tick 6 and from tick 20 to tick 60.
            "no liquidity in range",
            Box::new(move |bench: &mut Bench, key: &Address| {
                let l = liquidity as i128;
                write_array(bench, key, 0, false, &[(2, l), (6, -l), (20, l), (60, -l)]);
                price_at(bench, key, 10, 0);
            }),
        ),
        (
            "the price on an initialized tick",
            Box::new(move |bench: &mut Bench, key: &Address| price_at(bench, key, 4, liquidity)),
        ),
        (
            "the price in the last place of its array",
            Box::new(move |bench: &mut Bench, key: &Address| price_at(bench, key, 87, liquidity)),
        ),
        (
            "the price in the first place of its array",
            Box::new(move |bench: &mut Bench, key: &Address| price_at(bench, key, 0, liquidity)),
        ),
        (
            "an account longer than a pool's",
            Box::new(|bench: &mut Bench, key: &Address| {
                let mut account = bench.account(key).unwrap();
                account.data.extend_from_slice(&[0xAB; 47]);
                bench.svm.set_account(*key, account).unwrap();
            }),
        ),
    ] {
        let mut written = fresh.clone();
        write(&mut written, &key);
        fill_vaults(&mut written, &key);
        paid += paid_by_both(
            &format!("stable, {label}"),
            &case,
            &written,
            &key,
            20_000_000_000,
        );
        let opened = open(&written, &key);
        let quoted: Vec<_> = mints(&*opened)
            .iter()
            .map(|input| {
                let q = quote(
                    &written,
                    &*opened,
                    input,
                    20_000_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .unwrap();
                (q.fee_amount, q.walk_steps.unwrap())
            })
            .collect();
        println!("stable, {label}: {quoted:?}");
        steps.push(quoted);
    }
    // A rate of nothing charges nothing; the highest is 65,535
    // millionths of the input, rounded up on each turn.
    assert_eq!(
        steps[0].iter().map(|(fee, _)| *fee).collect::<Vec<_>>(),
        [0, 0]
    );
    for (fee, turns) in &steps[1] {
        let whole = (20_000_000_000u64 * 65_535).div_ceil(1_000_000);
        assert!((whole..whole + u64::from(*turns)).contains(fee), "{fee}");
    }
    // The tick in place 4 of the first array is initialized as recorded.
    let (first, _) = program::tick_array(&key, 0).unwrap();
    let array = fresh.account(&first).unwrap();
    assert!(TickArray::decode(&array.data)
        .unwrap()
        .tick(4)
        .unwrap()
        .is_some());
    assert_eq!(paid, 28, "paid by both");
}

// --- the adaptive fee, swap after swap ----------------------------------------------

/// What the clock did to an oracle's references when a swap started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Met {
    /// Inside the filter period: the references stayed.
    Stayed,
    /// From the filter period to the decay period: the reference is what
    /// the reduction left of the accumulator.
    Reduced,
    /// From the decay period on: nothing left of it.
    Decayed,
    /// References more than an hour old: set again whatever the periods.
    TooOld,
}

fn oracle_of(bench: &Bench, pool: &Address) -> Oracle {
    let (key, _) = program::oracle(pool).unwrap();
    Oracle::decode(&bench.account(&key).unwrap().data).unwrap()
}

/// **A sequence of swaps on a pool with an adaptive fee, the clock moved
/// between them**: each one quoted on the state the one before left and
/// paid to the atom, with its fee the program's. What the clock did to
/// the references at each swap is read off the oracle the program wrote,
/// against the periods of the pool's own tier, and counted.
fn adaptive_sequence(name: &str, steps: &[(u32, bool, u64, Mode)]) -> Vec<(Met, u16)> {
    let (case, mut bench, pool) = case(name);
    let key = pool.key();
    let mut pool = pool;
    let mut met = Vec::new();
    for (at, (wait, a_to_b, amount, mode)) in steps.iter().enumerate() {
        bench.advance(*wait);
        let now = bench.clock().unix_timestamp as u64;
        let before = oracle_of(&bench, &key).fee;
        let was = state(&bench, &key);
        let input = if *a_to_b {
            pool.pair().base.mint
        } else {
            pool.pair().quote.mint
        };
        let what = format!("{name}, swap {at}: {mode:?} {amount} of {input} after {wait} s");
        let (_, quoted, _) = held_at_its_quote(
            &what,
            &case,
            &mut bench,
            &*pool,
            &input,
            *amount,
            *mode,
            true,
            |_| {},
        )
        .unwrap_or_else(|| panic!("{what}: no quote"));
        // What the program wrote, against what the clock says it met.
        let after = oracle_of(&bench, &key).fee;
        let elapsed = now
            - before
                .last_reference_update_timestamp
                .max(before.last_major_swap_timestamp);
        let age = now - before.last_reference_update_timestamp;
        let group = was
            .tick_current
            .div_euclid(i32::from(before.tick_group_size));
        let kind = if age > 3_600 {
            Met::TooOld
        } else if elapsed < u64::from(before.filter_period) {
            Met::Stayed
        } else if elapsed < u64::from(before.decay_period) {
            Met::Reduced
        } else {
            Met::Decayed
        };
        let expected = match kind {
            Met::Stayed => (
                before.tick_group_index_reference,
                before.volatility_reference,
                before.last_reference_update_timestamp,
            ),
            Met::Reduced => (
                group,
                (u64::from(before.volatility_accumulator) * u64::from(before.reduction_factor)
                    / 10_000) as u32,
                now,
            ),
            Met::Decayed | Met::TooOld => (group, 0, now),
        };
        assert_eq!(
            (
                after.tick_group_index_reference,
                after.volatility_reference,
                after.last_reference_update_timestamp
            ),
            expected,
            "{what}: {kind:?}: the references the program wrote"
        );
        assert!(
            after.volatility_accumulator <= after.max_volatility_accumulator,
            "{what}"
        );
        println!(
            "{what}: {kind:?}, {} turns, fee {}, accumulator {} -> {}",
            quoted.walk_steps.unwrap(),
            quoted.fee_amount,
            before.volatility_accumulator,
            after.volatility_accumulator
        );
        met.push((kind, quoted.walk_steps.unwrap()));
        // The pool the swap left, opened again from the one held: the
        // same answers as opened from nothing.
        let again = pool.reopen(&bench.chain()).unwrap().unwrap();
        let opened = open(&bench, &key);
        for input in mints(&*opened) {
            assert_eq!(
                quote(
                    &bench,
                    &*again,
                    &input,
                    *amount,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                quote(
                    &bench,
                    &*opened,
                    &input,
                    *amount,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                "{what}: opened again"
            );
        }
        pool = again;
    }
    met
}

/// How many swaps of a sequence met each thing the clock does.
fn tally(met: &[(Met, u16)]) -> [usize; 4] {
    [Met::Stayed, Met::Reduced, Met::Decayed, Met::TooOld]
        .map(|kind| met.iter().filter(|(found, _)| *found == kind).count())
}

/// **The adaptive fee follows the program through a sequence**, on the
/// recorded pool of SOL against USDC with one, whose price is under zero
/// on the tick scale: swaps each way and in each mode that cross its
/// groups of ticks, at the same second, a second short of the filter
/// period and at it, a second short of the decay period and at it, past
/// it, and with references more than an hour old.
#[test]
fn an_adaptive_fee_follows_the_program_through_a_sequence() {
    use Mode::{ExactIn, ExactOut};
    let met = adaptive_sequence(
        "adaptive",
        &[
            (0, true, 4_000_000, ExactIn),
            (0, true, 2_000_000, ExactIn),
            (29, false, 400_000, ExactIn),
            (1, false, 500_000, ExactIn),
            (30, true, 300_000, ExactOut),
            (599, true, 3_000_000, ExactIn),
            (600, false, 6_000_000, ExactOut),
            (601, true, 5_000_000, ExactIn),
            (5, false, 300_000, ExactIn),
            (24, false, 250_000, ExactIn),
            (1, true, 1_000_000, ExactIn),
            (3_600, true, 1_000_000, ExactIn),
            (0, false, 100_000, ExactIn),
            (3_601, false, 150_000, ExactOut),
            (40, true, 8_000_000, ExactIn),
            (40, false, 900_000, ExactIn),
        ],
    );
    let most = met.iter().map(|(_, turns)| *turns).max().unwrap();
    assert_eq!(
        (tally(&met), most),
        ([7, 4, 3, 2], 9),
        "stayed, reduced, decayed, too old; turns"
    );
}

/// **The same on a pool priced over zero on the tick scale**, with a
/// wide tick spacing and little liquidity: the recorded thin pool.
#[test]
fn an_adaptive_fee_follows_the_program_over_zero() {
    use Mode::{ExactIn, ExactOut};
    let met = adaptive_sequence(
        "thin",
        &[
            (0, true, 2_000_000_000, ExactIn),
            (10, false, 4_000_000_000, ExactIn),
            (30, false, 3_000_000_000, ExactOut),
            (100, true, 6_000_000_000, ExactIn),
            (599, true, 500_000_000, ExactOut),
            (600, false, 9_000_000_000, ExactIn),
            (0, true, 9_000_000_000, ExactIn),
            (3_700, false, 1_000_000_000, ExactIn),
        ],
    );
    let most = met.iter().map(|(_, turns)| *turns).max().unwrap();
    assert_eq!(
        (tally(&met), most),
        ([2, 3, 1, 2], 21),
        "stayed, reduced, decayed, too old; turns"
    );
}

// --- mints that withhold on a transfer ----------------------------------------------

/// One schedule of a mint's transfer fee: the epoch it applies from, the
/// most it withholds, and its basis points.
type Schedule = (u64, u64, u16);

/// Writes the two schedules of the mint's transfer fee.
fn write_schedules(bench: &mut Bench, mint: &Address, older: Schedule, newer: Schedule) {
    let value = extension_at(bench, mint, 1);
    rewrite(bench, mint, |d| {
        for (at, (epoch, most, bps)) in [(value + 72, older), (value + 90, newer)] {
            d[at..at + 8].copy_from_slice(&epoch.to_le_bytes());
            d[at + 8..at + 16].copy_from_slice(&most.to_le_bytes());
            d[at + 16..at + 18].copy_from_slice(&bps.to_le_bytes());
        }
    });
}

/// What a transfer of `amount` withholds under `schedule`, by the token
/// program's own rule, written here a second time.
fn withheld((_, most, bps): Schedule, amount: u64) -> u64 {
    let raw = (u128::from(amount) * u128::from(bps)).div_ceil(10_000);
    u64::try_from(raw).unwrap().min(most)
}

/// **A mint's transfer fee is priced as the program prices it, at the
/// epoch in force.** The recorded pool of a mint that withholds, with its
/// two schedules written: the newer one from the next epoch, from this
/// one and from the last; a fee capped at a few atoms; a fee of all but a
/// basis point; a fee of the whole, up to its maximum. Each way and in
/// each mode, at three amounts: the swap is paid to the atom, and what
/// the program's event says each mint withheld is the schedule's in force
/// on what the trader gave and on what the pool sent.
#[test]
fn a_mints_transfer_fee_is_priced_at_the_epoch_in_force() {
    let (case, fresh, pool) = case("transfer-fee");
    let key = pool.key();
    let mint = pool.pair().quote.mint;
    assert_eq!(pool.pair().quote.token_program, TOKEN_2022_PROGRAM);
    let epoch = fresh.clock().epoch;
    let (mut paid, mut nothing, mut short) = (0, 0, 0);
    for (label, older, newer) in [
        (
            "the newer from the next epoch",
            (0, u64::MAX, 0),
            (epoch + 1, u64::MAX, 500),
        ),
        (
            "the newer from this epoch",
            (0, u64::MAX, 0),
            (epoch, u64::MAX, 500),
        ),
        (
            "the newer since the last epoch",
            (0, u64::MAX, 700),
            (epoch - 1, u64::MAX, 500),
        ),
        (
            "the older until the next epoch",
            (epoch - 5, u64::MAX, 700),
            (epoch + 1, u64::MAX, 500),
        ),
        (
            "capped at 5,000 atoms",
            (0, 5_000, 300),
            (epoch, 5_000, 300),
        ),
        ("capped at nothing", (0, 0, 300), (epoch, 0, 300)),
        (
            "all but a basis point",
            (0, u64::MAX, 9_999),
            (epoch, u64::MAX, 9_999),
        ),
        (
            "the whole, up to a million atoms",
            (0, 1_000_000, 10_000),
            (epoch, 1_000_000, 10_000),
        ),
        ("no fee", (0, 0, 0), (epoch, 0, 0)),
    ] {
        let in_force = if epoch >= newer.0 { newer } else { older };
        let mut written = fresh.clone();
        write_schedules(&mut written, &mint, older, newer);
        let opened = open(&written, &key);
        for input in mints(&*opened) {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in [777u64, 4_000_000, 3_000_000_000] {
                    let what = format!("transfer-fee, {label}: {mode:?} {amount} of {input}");
                    let mut bench = written.clone();
                    let Some((req, _, ran)) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*opened,
                        &input,
                        amount,
                        mode,
                        false,
                        |_| {},
                    ) else {
                        // No quote: nothing of the amount arrives, or
                        // what would be sent for it is past a balance.
                        let refusal = quote(&written, &*opened, &input, amount, mode, Walk::WIDEST)
                            .unwrap_err();
                        assert_eq!(refusal, Refusal::NoDepth, "{what}");
                        let req = match mode {
                            Mode::ExactIn => request(&written, &*opened, &input, amount, 0, mode),
                            Mode::ExactOut => {
                                request(&written, &*opened, &input, u64::MAX / 4, amount, mode)
                            }
                        };
                        let leg = opened
                            .leg(&req, &written.chain(), &written.clock())
                            .unwrap();
                        let mut run = written.clone();
                        let trader = run.trader;
                        let side = opened.pair().side(&input).unwrap();
                        run.fund(&trader, &side.mint, &side.token_program, req.max_in())
                            .unwrap();
                        let why = run.run(&leg).err().unwrap_or_else(|| panic!("{what}: ran"));
                        if is_the_venues(&why, &PROGRAM, NOTHING_TO_TRADE) {
                            nothing += 1;
                        } else {
                            // The pool cannot send what the fee takes on
                            // top: past its arrays, or past its vault.
                            assert!(
                                is_the_venues(&why, &PROGRAM, PAST_THE_ARRAYS)
                                    || is_an_error_of(&why, &TOKEN_2022_PROGRAM),
                                "{what}: {why}"
                            );
                            short += 1;
                        }
                        continue;
                    };
                    let event = traded(&ran.outcome.logs);
                    let (fee_in, fee_out) = if input == mint {
                        (withheld(in_force, event.input), 0)
                    } else {
                        (0, withheld(in_force, event.output))
                    };
                    assert_eq!(
                        (event.input_withheld, event.output_withheld),
                        (fee_in, fee_out),
                        "{what}: what the program says the mint withheld"
                    );
                    assert_eq!(event.input, req.amount_in, "{what}");
                    assert_eq!(event.output - fee_out, req.amount_out, "{what}");
                    paid += 1;
                }
            }
        }
    }
    println!("{paid} paid, {nothing} of which nothing arrives, {short} the pool cannot send");
    assert_eq!(
        (paid, nothing, short),
        (106, 2, 0),
        "paid, nothing arrives, cannot send"
    );
}

// --- the price before a swap moves it ------------------------------------------

/// **What an amount is worth before a swap moves the pool is a price the
/// program's swaps never beat, and small ones come to.** On every recorded
/// pool, each way, from a thousand atoms to a billion: the program pays
/// no more than the spot answer for the amount, and the output it paid,
/// pinned, takes no less than the answer for it. The nearest swap of each
/// way is short of its answer by under six parts in ten thousand: its own
/// move of the price, its fee rounded up to an atom, and the atom the
/// answer rounds up. Swaps of more turns than a transaction has compute
/// for are left out.
#[test]
fn the_spot_answer_is_a_price_no_swap_beats_and_small_ones_reach() {
    use dad_venue::Query;
    use dad_venue_orca_whirlpool::Whirlpool;
    let (mut ran_all, mut ways, mut nearest_worst) = (0u32, 0u32, 0u128);
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let chain = fresh.chain();
            let clock = fresh.clock();
            let typed = Whirlpool::at(pool.key(), &chain).unwrap();
            for input in mints(&*pool) {
                let spot = |amount: u64, mode: Mode| {
                    typed.at_spot(&Query {
                        accounts: &chain,
                        clock: &clock,
                        input,
                        amount,
                        mode,
                        walk: Walk::WIDEST,
                    })
                };
                let mut nearest = None;
                for amount in [1_000u64, 100_000, 10_000_000, 1_000_000_000] {
                    let what = format!("{name}: {amount} of {input}");
                    // A swap a transaction has the compute for.
                    match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                        Ok(quoted) if quoted.walk_steps.is_some_and(|turns| turns <= 20) => {}
                        _ => continue,
                    }
                    let mut bench = fresh.clone();
                    let Some((req, _, _)) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        &input,
                        amount,
                        Mode::ExactIn,
                        false,
                        |_| {},
                    ) else {
                        continue;
                    };
                    let worth = spot(amount, Mode::ExactIn)
                        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                    let received = req.amount_out;
                    assert!(received <= worth, "{what}: paid {received}, worth {worth}");
                    let short = u128::from(worth - received) * 1_000_000 / u128::from(worth);
                    nearest = Some(nearest.map_or(short, |was: u128| was.min(short)));
                    ran_all += 1;
                    if received == 0 {
                        continue;
                    }
                    let cost = spot(received, Mode::ExactOut).unwrap();
                    let mut bench = fresh.clone();
                    let (pinned, _, _) = held_at_its_quote(
                        &what,
                        &case,
                        &mut bench,
                        &*pool,
                        &input,
                        received,
                        Mode::ExactOut,
                        false,
                        |_| {},
                    )
                    .unwrap_or_else(|| panic!("{what}: no pinned quote of {received}"));
                    assert!(
                        pinned.amount_in >= cost,
                        "{what}: took {}, costs {cost}",
                        pinned.amount_in
                    );
                    ran_all += 1;
                }
                if let Some(short) = nearest {
                    ways += 1;
                    nearest_worst = nearest_worst.max(short);
                }
            }
        }
    }
    println!("{ran_all} swaps; the nearest of each of {ways} ways short of its answer by {nearest_worst} per million at most");
    assert_eq!(
        (ran_all, ways),
        (155, 20),
        "swaps held to the spot answer, and the ways"
    );
    // The way whose nearest swap is furthest: USDC into the pool with an
    // adaptive fee, where the least fee of a swap is an atom of USDC.
    assert_eq!(nearest_worst, 591, "per million");
}

// --- what a swap burns, on states the cases do not have ------------------------

/// **Rewards `0..n` of `pool` written**, each with a mint and `emissions`
/// a second in Q64.64, counted last `ago` seconds before the clock; the
/// others with no mint.
fn write_rewards(bench: &mut Bench, pool: &Address, n: usize, emissions: u128, ago: u64) {
    let now = bench.clock().unix_timestamp as u64;
    rewrite(bench, pool, |d| {
        d[261..269].copy_from_slice(&(now - ago).to_le_bytes());
        for reward in 0..3 {
            let at = 269 + reward * 128;
            d[at..at + 128].fill(0);
            if reward < n {
                d[at..at + 32].fill(0x51 + reward as u8);
                d[at + 96..at + 112].copy_from_slice(&emissions.to_le_bytes());
            }
        }
    });
}

/// **Every `every`-th tick initialized** in the arrays from two under the
/// one `tick` is in to three over it, each adding `net` to the liquidity
/// whichever way a swap crosses it.
fn every_tick(
    bench: &mut Bench,
    pool: &Address,
    tick: i32,
    dynamic: bool,
    net: i128,
    every: usize,
) {
    let spacing = i32::from(state(bench, pool).tick_spacing);
    let span = 88 * spacing;
    let first = tick.div_euclid(span) * span;
    for k in -2..=3 {
        let start = first + k * span;
        let on: Vec<(usize, i128)> = (0..88)
            .step_by(every)
            .map(|place| {
                let at = start + place as i32 * spacing;
                (place, if at <= tick { -net } else { net })
            })
            .collect();
        write_array(bench, pool, start, dynamic, &on);
    }
}

/// **What a leg declares over what its swap burnt, at the least**, on
/// `bench`: each way and in each mode over `amounts` of the input and
/// of the output, every swap a transaction has the compute for held at
/// its quote. And how many ran.
fn least_margin(
    what: &str,
    case: &Case,
    bench: &Bench,
    key: &Address,
    amounts: [&[u64]; 2],
) -> (i64, u32) {
    let opened = open(bench, key);
    let [a, b] = mints(&*opened);
    let (mut least, mut ran_all) = (i64::MAX, 0);
    for (input, mode, amounts) in [
        (a, Mode::ExactIn, amounts[0]),
        (a, Mode::ExactOut, amounts[1]),
        (b, Mode::ExactIn, amounts[1]),
        (b, Mode::ExactOut, amounts[0]),
    ] {
        for amount in amounts {
            let what = format!("{what}: {mode:?} {amount} of {input}");
            let Ok(quoted) = quote(bench, &*opened, &input, *amount, mode, Walk::WIDEST) else {
                continue;
            };
            let req = request_of(bench, &*opened, &input, *amount, mode, &quoted);
            let leg = opened.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            // What `dad-tx` sends, beside the creation of the two token
            // accounts the bench's transaction carries.
            let units = dad_tx::budget::LegUnits::of(opened.info(), &req, &leg);
            if dad_tx::budget::compute_limit(&[units], &creations(bench, &leg)).is_err() {
                continue;
            }
            let mut run = bench.clone();
            let (_, _, ran) = held_at_its_quote(
                &what,
                case,
                &mut run,
                &*opened,
                &input,
                *amount,
                mode,
                false,
                |_| {},
            )
            .unwrap_or_else(|| panic!("{what}: no quote"));
            least = least.min(i64::from(ran.leg.compute_units) - ran.leg_units() as i64);
            ran_all += 1;
        }
    }
    (least, ran_all)
}

/// **A leg declares no less than its swap burns on a long walk deep under
/// zero, across every tick, with three rewards.** Written on the stable
/// pool, a spacing of one: the price at tick −261,900 with 10¹⁴ of
/// liquidity in range, every tick of six arrays initialized, three
/// rewards, ended, emitting 2¹⁶ atoms a second, 2⁴³ and 2³² atoms a
/// second over longer times (2⁸⁰, 2¹⁰⁷ and 2⁹⁶ in the program's fixed
/// point over 2⁶⁴, which the labels give); once on arrays of the dynamic
/// layout. Each way and in each mode, from short walks to the longest a
/// transaction has the compute for: each swap pays its quote to the
/// atom, and its leg declares at least what it burnt, by this much at the
/// least.
#[test]
fn a_leg_declares_no_less_than_a_deep_walk_with_rewards_burns() {
    let (case, fresh, pool) = case("stable");
    let key = pool.key();
    let long: Vec<u64> = (8..=40)
        .step_by(2)
        .map(|k| k * 12_500_000_000_000_000)
        .collect();
    let short: Vec<u64> = (8..=40).step_by(2).map(|k| k * 1_000_000).collect();
    let mut found = Vec::new();
    for (label, rewards, emissions, ago, dynamic) in [
        ("three rewards ended", 3, 0, 400, false),
        ("three rewards at 2^80", 3, 1 << 80, 400, false),
        ("three rewards at 2^107", 3, 1 << 107, 1 << 20, false),
        (
            "three rewards at 2^96, counted 10^9 seconds ago",
            3,
            1 << 96,
            1_000_000_000,
            false,
        ),
        (
            "dynamic arrays, three rewards at 2^80",
            3,
            1 << 80,
            400,
            true,
        ),
    ] {
        let mut bench = fresh.clone();
        fill_vaults(&mut bench, &key);
        price_at(&mut bench, &key, -261_900, 100_000_000_000_000);
        write_rewards(&mut bench, &key, rewards, emissions, ago);
        every_tick(&mut bench, &key, -261_900, dynamic, 1_000_000, 1);
        let (least, ran) = least_margin(label, &case, &bench, &key, [&long, &short]);
        println!("{label}: {ran} swaps, the least margin {least}");
        found.push((label, least, ran));
    }
    // One walk more of each runs than where `dad-tx` counted 30,000 for
    // each account created: it counts each creation by what it meets, and
    // the transaction of that walk is within the most a transaction has.
    assert_eq!(
        found,
        [
            ("three rewards ended", 5_290, 23),
            ("three rewards at 2^80", 4_471, 23),
            ("three rewards at 2^107", 3_853, 23),
            ("three rewards at 2^96, counted 10^9 seconds ago", 3_829, 23),
            ("dynamic arrays, three rewards at 2^80", 9_586, 19),
        ],
        "the least a leg declares over its swap's burn, and the swaps run"
    );
}

/// **What one swap burns on `with` over what it burns on `without`, and
/// what its leg declares over**, the two states differing in one thing:
/// the swap held at its quote on each, and the quote the same on both.
#[allow(clippy::too_many_arguments)]
fn burnt_more(
    what: &str,
    case: &Case,
    [with, without]: [&Bench; 2],
    key: &Address,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> (i64, i64) {
    let mut burnt = [0i64; 2];
    let mut declared = [0i64; 2];
    let mut quoted = [0u64; 2];
    for (at, bench) in [with, without].into_iter().enumerate() {
        let opened = open(bench, key);
        let mut run = bench.clone();
        let (_, q, ran) = held_at_its_quote(
            what,
            case,
            &mut run,
            &*opened,
            input,
            amount,
            mode,
            false,
            |_| {},
        )
        .unwrap_or_else(|| panic!("{what}: no quote"));
        burnt[at] = ran.leg_units() as i64;
        declared[at] = i64::from(ran.leg.compute_units);
        quoted[at] = q.amount;
    }
    assert_eq!(quoted[0], quoted[1], "{what}: the same swap on both");
    (burnt[0] - burnt[1], declared[0] - declared[1])
}

/// **Each part of what a leg declares covers what the program burns for
/// it**, held on the program by pairs of states written on the stable
/// pool that differ in that part alone, the same swaps run on both: the
/// leg declares no less more on the one than the program burns more.
///
/// - A reward counted forward to the clock, at the operands of the
///   costliest count found: 3 rewards emitting `2¹²⁸ / 3` a second in the
///   program's fixed point over 2⁶⁴ (a third of 2⁶⁴ atoms), last counted
///   2 seconds before the clock, at a liquidity of 2³²; against none. One
///   turn each way.
/// - A reward at each tick a swap crosses: 3 rewards emitting nothing
///   against none, on walks across every tick deep under zero.
/// - Arrays of the dynamic layout against the fixed one, on those walks,
///   and on walks across every eleventh tick, where the places an array
///   passes between two ticks are most of what it costs.
/// - An array the chain does not have, named by the leg: the program
///   derives its address, 1,500 units a try. On the stable pool the array
///   of first tick −4,928 has an address of bump 249, seven tries; against
///   an array of no tick initialized there.
///
/// What the program burns more is pinned, at the least and at the most.
#[test]
fn each_part_of_a_leg_covers_what_the_program_burns_for_it() {
    let (case, fresh, pool) = case("stable");
    let key = pool.key();
    let [a, b] = mints(&*pool);
    let mut tally = Vec::new();
    let mut hold = |label: &'static str, pairs: Vec<(i64, i64)>| {
        for (burns, declares) in &pairs {
            assert!(
                declares >= burns,
                "{label}: declared {declares} more, burnt {burns} more"
            );
        }
        let least = pairs.iter().map(|(burns, _)| *burns).min().unwrap();
        let most = pairs.iter().map(|(burns, _)| *burns).max().unwrap();
        println!(
            "{label}: {} swaps, burnt {least} to {most} more",
            pairs.len()
        );
        tally.push((label, pairs.len(), least, most));
    };

    // The costliest count of a reward.
    let mut none = fresh.clone();
    fill_vaults(&mut none, &key);
    price_at(&mut none, &key, state(&fresh, &key).tick_current, 1 << 32);
    write_rewards(&mut none, &key, 0, 0, 2);
    let mut counted = none.clone();
    write_rewards(&mut counted, &key, 3, u128::MAX / 3, 2);
    let mut pairs = Vec::new();
    for input in [a, b] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            pairs.push(burnt_more(
                "a reward counted",
                &case,
                [&counted, &none],
                &key,
                &input,
                1,
                mode,
            ));
        }
    }
    hold("three rewards counted at their costliest", pairs);

    // Walks deep under zero, across every tick or every eleventh.
    let walk = |rewards: usize, dynamic: bool, every: usize| {
        let mut bench = fresh.clone();
        fill_vaults(&mut bench, &key);
        price_at(&mut bench, &key, -261_900, 100_000_000_000_000);
        write_rewards(&mut bench, &key, rewards, 0, 400);
        every_tick(&mut bench, &key, -261_900, dynamic, 1_000_000, every);
        bench
    };
    let (plain, rewarded, dynamic) = (walk(0, false, 1), walk(3, false, 1), walk(0, true, 1));
    let (sparse, sparse_dynamic) = (walk(0, false, 11), walk(0, true, 11));
    let amounts: Vec<u64> = [1u64, 4, 8, 12, 16, 20]
        .iter()
        .map(|k| k * 12_500_000_000_000_000)
        .collect();
    let (mut crossed, mut layout) = (Vec::new(), Vec::new());
    for amount in &amounts {
        let what = format!("a walk of {amount}");
        crossed.push(burnt_more(
            &what,
            &case,
            [&rewarded, &plain],
            &key,
            &a,
            *amount,
            Mode::ExactIn,
        ));
        layout.push(burnt_more(
            &what,
            &case,
            [&dynamic, &plain],
            &key,
            &a,
            *amount,
            Mode::ExactIn,
        ));
    }
    hold("three rewards at each tick crossed", crossed);
    hold("arrays of the dynamic layout", layout);
    let mut places = Vec::new();
    for k in [1u64, 10, 25, 38] {
        let amount = k * 12_500_000_000_000_000;
        let what = format!("a walk of {amount} across every eleventh tick");
        places.push(burnt_more(
            &what,
            &case,
            [&sparse_dynamic, &sparse],
            &key,
            &a,
            amount,
            Mode::ExactIn,
        ));
    }
    hold(
        "arrays of the dynamic layout, a tick every eleven places",
        places,
    );

    // An array the chain does not have.
    let start = -4_928;
    let (absent, bump) = program::tick_array(&key, start).unwrap();
    assert_eq!(bump, 249);
    let mut made = fresh.clone();
    fill_vaults(&mut made, &key);
    price_at(&mut made, &key, start + 88 + 5, 100_000_000_000_000);
    write_array(&mut made, &key, start + 88, false, &[(1, -1_000)]);
    write_array(&mut made, &key, start - 88, false, &[(1, -1_000)]);
    let mut missing = made.clone();
    write_array(&mut made, &key, start, false, &[]);
    remove(&mut missing, &absent);
    let mut pairs = Vec::new();
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        for amount in [1_000u64, 1_000_000, 1_000_000_000, 100_000_000_000] {
            let what = format!("an array absent: {mode:?} {amount}");
            pairs.push(burnt_more(
                &what,
                &case,
                [&missing, &made],
                &key,
                &a,
                amount,
                mode,
            ));
        }
    }
    hold("an array absent, of bump 249", pairs);
    assert_eq!(
        tally,
        [
            ("three rewards counted at their costliest", 4, 3_057, 3_085),
            ("three rewards at each tick crossed", 6, 1_137, 3_756),
            ("arrays of the dynamic layout", 6, 4_840, 84_645),
            (
                "arrays of the dynamic layout, a tick every eleven places",
                4,
                142,
                17_630
            ),
            ("an array absent, of bump 249", 8, 9_286, 10_737),
        ],
        "swaps, burnt more at the least and at the most"
    );
}

/// **A walk under an adaptive fee that skips a range with no liquidity
/// and lands on the edge of a group of ticks.** Written on the stable
/// pool made again at an adaptive tier ([`made_adaptive`]): the price at tick −150 with no liquidity in range, an oracle of
/// groups of four ticks and a wide core, and the first initialized tick
/// each way on the edge of a group, −160 going down and −140 going up,
/// adding liquidity; past it a few more. The walk skips the dry range in
/// one turn, lands on the edge, and goes on group by group: going down
/// from the group the edge is the first tick of, going up from the group
/// under the edge, which it has walked. Each way and in each mode, from an atom to more
/// than the pool holds: every swap the module quotes pays to the atom
/// with the program's fee.
#[test]
fn a_skip_that_lands_on_the_edge_of_a_group_is_paid_by_both() {
    let (case, mut fresh, pool) = case("stable");
    let key = made_adaptive(&mut fresh, &pool.key());
    let now = fresh.clock().unix_timestamp as u64;
    let oracle = OracleOf {
        trade_enable: 0,
        filter_period: 30,
        decay_period: 600,
        reduction_factor: 5_000,
        control_factor: 40_000,
        max_accumulator: 3_000_000,
        group_size: 4,
        major_ticks: 0x7FFF,
        last_reference_update: now,
        last_major_swap: now,
        volatility_reference: 0,
        reference_group: (-150i32).div_euclid(4),
        accumulator: 0,
    };
    const DEEP: i128 = 1_000_000_000_000;
    let [a, b] = mints(&*pool);
    let mut tally = Vec::new();
    for (label, input, arrays) in [
        (
            "down",
            a,
            [
                (-176, vec![(16, -DEEP), (4, -1_000)]),
                (-264, vec![(40, -1_000)]),
                (-352, vec![(40, -1_000)]),
            ],
        ),
        (
            "up",
            b,
            [
                (-176, vec![(36, DEEP), (60, 1_000)]),
                (-88, vec![(40, 1_000)]),
                (0, vec![(40, 1_000)]),
            ],
        ),
    ] {
        let mut bench = fresh.clone();
        fill_vaults(&mut bench, &key);
        price_at(&mut bench, &key, -150, 0);
        for (start, on) in &arrays {
            write_array(&mut bench, &key, *start, false, on);
        }
        write_oracle(&mut bench, &key, &oracle);
        let opened = open(&bench, &key);
        let (mut paid, mut refused) = (0, 0);
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            for amount in (0..18).flat_map(|k| [1, 3].map(|m| m * 10u64.pow(k))) {
                let what = format!("skip {label}: {mode:?} {amount}");
                let mut run = bench.clone();
                match held_at_its_quote(
                    &what,
                    &case,
                    &mut run,
                    &*opened,
                    &input,
                    amount,
                    mode,
                    false,
                    |_| {},
                ) {
                    Some(_) => paid += 1,
                    None => refused += 1,
                }
            }
        }
        tally.push((label, paid, refused));
    }
    assert_eq!(
        tally,
        [("down", 40, 32), ("up", 42, 30)],
        "paid by both, no quote"
    );
}
