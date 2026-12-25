//! **Meteora DLMM Pro, proved on the recorded pools.**
//!
//! Each recorded pool is opened by the module from the bench's accounts.
//! The module quotes, builds, and the program runs what it built with a
//! slippage of zero: a quote one atom above what the program pays reverts,
//! one atom below fails the comparison. The pools cover liquidity and limit
//! orders, the fee on either side, every kind of base fee with and without
//! the dynamic one, rewards, mints under Token-2022 and a bitmap extension.

use std::sync::Arc;

use dad_conformance::bench::wallet;
use dad_conformance::proof::{
    holds, is_an_error_of, is_the_venues, names, one_atom_short, quote, recorded, request, swap,
    trades_by_its_bytes, unaccounted, with_input,
};
use dad_conformance::{Bench, Case};
use dad_tx::budget::COMPUTE_UNITS_MOST;
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_dlmm_pro::{program, MODULE};

const CASES: &str = "dlmm-pro-";

/// `ExceededSlippage`.
const TOO_LITTLE_PAID: u32 = 6_019;
/// `InvalidActivationAccess`: the pool does not swap, or not yet.
const NOT_OPEN: u32 = 6_040;
/// `ActionDisabled`: the circuit breaker turned the action off.
const ACTION_DISABLED: u32 = 6_053;

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(7);

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 6] = [
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
];

fn cases() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
}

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

fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The first amount of the ladder the pool prices for `input`, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER.iter().find_map(|amount| {
        quote(bench, pool, input, *amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (*amount, quoted.amount))
    })
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    use dad_conformance::bench::WALLETS;
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{what}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
                let leg = match pool.leg(&req, &bench.chain(), &bench.clock()) {
                    Ok(leg) => leg,
                    // A pool with nothing to sell that way.
                    Err(Decline::Layout(_)) => continue,
                    Err(decline) => panic!("{what}: {decline}"),
                };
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
    assert_eq!((read, named), (76, 3672), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool. Where the module has no number, the program
/// refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut nothing, mut past_a_transaction) = (0, 0, 0, 0);
    let mut short: Vec<String> = Vec::new();
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        assert!(
                            [pair.base.mint, pair.quote.mint].contains(&quoted.fee_mint),
                            "{what}"
                        );
                        let mut bench = fresh.clone();
                        let mut req =
                            request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        req.walk_steps = quoted.walk_steps;
                        // A walk of more turns than a transaction has units
                        // for is not sent.
                        let declared = pool
                            .leg(&req, &bench.chain(), &bench.clock())
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .compute_units;
                        if declared > COMPUTE_UNITS_MOST {
                            past_a_transaction += 1;
                            continue;
                        }
                        one_atom_short(&bench, &*pool, &req, TOO_LITTLE_PAID)
                            .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| {
                                panic!("{what}: quoted {}: {why}", quoted.amount)
                            });
                        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let received = ran.outcome.token_delta(&ran.leg.destination);
                        let paid = -ran.outcome.token_delta(&ran.leg.source);
                        assert_eq!(
                            (paid, received),
                            (i128::from(amount), i128::from(quoted.amount)),
                            "{what}: paid and received"
                        );
                        let units = ran.leg_units();
                        if u64::from(ran.leg.compute_units) * 5 < units * 6 {
                            short.push(format!(
                                "{what}: burnt {units} of the {} declared",
                                ran.leg.compute_units
                            ));
                        }
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let mut bench = fresh.clone();
                        let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                        let sent = match swap(&mut bench, &*pool, &req) {
                            Ok(sent) => sent,
                            // No array that way holds anything.
                            Err(Decline::Layout(_)) => {
                                nothing += 1;
                                continue;
                            }
                            Err(decline) => panic!("{what}: {decline}"),
                        };
                        let why = sent.outcome.err().unwrap_or_else(|| {
                            panic!("{what}: the module refuses and the program ran")
                        });
                        assert!(
                            is_an_error_of(&why, &program::PROGRAM),
                            "{what}: not the program's own refusal: {why}"
                        );
                        refused += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    assert_eq!(short, Vec::<String>::new(), "swaps with no fifth of margin");
    assert_eq!(
        (ran_all, refused, nothing, past_a_transaction),
        (56, 46, 6, 0),
        "swaps to the atom, refused by both, with nothing that way, past a transaction"
    );
}

/// **A leg for another wallet pays that wallet**, each way.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_all = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(
                MODULE.info().pays_another_wallet(&pair, &input),
                "{name}: {input}"
            );
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let what = format!("{name}: {input} for another wallet");
            let mut bench = fresh.clone();
            let mut req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &fresh.chain(),
                &fresh.clock(),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
            req.recipient = ANOTHER;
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
    assert_eq!(paid_all, 16, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            let what = format!("{name}: {amount} of {input}, another payer");
            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let trader = bench.trader;
            let lamports = bench.account(&trader).unwrap().lamports;
            let req = request(&bench, &*pool, &input, amount, pays, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, pays))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                bench.account(&trader).unwrap().lamports,
                lamports,
                "{what}: the trader's lamports"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 16, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut ran_all = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 10_000_000u64, 3_333_333u64),
            (pair.base.mint, 9_000_000, 2_000_000),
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
                "{what}: received"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 14, "legs run with another input");
}

/// Writes over the data of the account at `key`.
fn write(bench: &mut Bench, key: &Address, edit: impl FnOnce(&mut [u8])) {
    let mut account = bench.account(key).expect("an account of the case");
    edit(&mut account.data);
    bench.svm.set_account(*key, account).unwrap();
}

/// **The pool authority holding a circuit breaker** that turns off the
/// actions of the bits of `off`; with `None`, lamports and no breaker.
fn breaker(bench: &mut Bench, off: Option<u64>) {
    let len = dad_venue_dlmm_pro::accounts::BREAKER_LEN;
    let account = match off {
        Some(off) => {
            let mut data = vec![0; len];
            data[..8].copy_from_slice(&program::account::CIRCUIT_BREAKER);
            data[8..16].copy_from_slice(&off.to_le_bytes());
            // Its nonce: set once.
            data[16..24].copy_from_slice(&1u64.to_le_bytes());
            solana_account::Account {
                lamports: bench.svm.minimum_balance_for_rent_exemption(len),
                data,
                owner: program::PROGRAM,
                executable: false,
                rent_epoch: u64::MAX,
            }
        }
        None => solana_account::Account {
            lamports: 1_000_000,
            data: Vec::new(),
            owner: dad_token::address::SYSTEM_PROGRAM,
            executable: false,
            rent_epoch: u64::MAX,
        },
    };
    bench
        .svm
        .set_account(program::POOL_AUTHORITY, account)
        .unwrap();
}

/// **The data of a `swap_partial_fill`** of `amount` at most, paying
/// `least` at least, stopping at the tick `limit` where one is named: no
/// limit on the fees, no hook's accounts.
fn partial_fill(amount: u64, least: u64, limit: Option<i32>) -> Vec<u8> {
    let mut data = program::instruction::SWAP_PARTIAL_FILL.to_vec();
    data.extend(amount.to_le_bytes());
    data.extend(least.to_le_bytes());
    match limit {
        Some(tick) => {
            data.push(1);
            data.extend(tick.to_le_bytes());
        }
        None => data.push(0),
    }
    data.extend([0, 0, 0]);
    data.extend(0u32.to_le_bytes());
    data
}

/// **A partial fill of `amount` of `input`**, sent on `on` as the leg the
/// module builds on `built` for an exact input of `amount`, its data that
/// of the partial fill: what it took from the trader and what it paid, or
/// the runtime's error; the module's decline where it builds no leg.
fn fill_in_part(
    built: &Bench,
    on: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    limit: Option<i32>,
) -> Result<Result<(u64, u64), String>, Decline> {
    let req = request(built, pool, input, amount, 1, Mode::ExactIn);
    let mut leg = pool.leg(
        &LegReq {
            walk_steps: Some(64),
            ..req
        },
        &built.chain(),
        &built.clock(),
    )?;
    leg.swap.data = partial_fill(amount, 0, limit);
    let mut bench = on.clone();
    let side = pool.pair().side(input).expect("a mint of the pool");
    let trader = bench.trader;
    bench
        .fund(&trader, &side.mint, &side.token_program, amount)
        .unwrap();
    Ok(bench.run(&leg).map(|outcome| {
        let taken = -outcome.token_delta(&leg.source);
        let paid = outcome.token_delta(&leg.destination);
        (u64::try_from(taken).unwrap(), u64::try_from(paid).unwrap())
    }))
}

/// The bench at another slot and second.
fn at(bench: &mut Bench, slot: u64, unix_timestamp: i64) {
    let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
    clock.slot = slot;
    clock.unix_timestamp = unix_timestamp;
    bench.svm.set_sysvar(&clock);
}

/// The module and the program on one swap of a written state: `true` where
/// both swap, to the atom, `false` where both refuse.
fn agree(bench: &Bench, case: &Case, input: &Address, amount: u64, what: &str) -> bool {
    let pool = open(bench, case);
    let mut bench = bench.clone();
    match quote(&bench, &*pool, input, amount, Mode::ExactIn, Walk::WIDEST) {
        Ok(quoted) => {
            let mut req = request(&bench, &*pool, input, amount, quoted.amount, Mode::ExactIn);
            req.walk_steps = quoted.walk_steps;
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(quoted.amount),
                "{what}: received"
            );
            assert!(
                u64::from(ran.leg.compute_units) * 5 >= ran.leg_units() * 6,
                "{what}: burnt {} of the {} declared",
                ran.leg_units(),
                ran.leg.compute_units
            );
            true
        }
        Err(refusal) => {
            let req = request(&bench, &*pool, input, amount, 1, Mode::ExactIn);
            if let Ok(sent) = swap(&mut bench, &*pool, &req) {
                let why = sent.outcome.err().unwrap_or_else(|| {
                    panic!("{what}: the module refuses ({refusal}) and the program swapped")
                });
                assert!(is_an_error_of(&why, &program::PROGRAM), "{what}: {why}");
            }
            false
        }
    }
}

/// **Every kind of fee, at every moment of its schedule, is the program's**:
/// a base that stands, that falls with time and that falls with the price,
/// linear and compound, before the pool's point, along the schedule and
/// past it; the part that grows with volatility inside its filter, its
/// decay and past both, and with a reference an hour old; and the fee taken
/// from the output and always in token Y.
#[test]
fn every_fee_schedule_is_the_programs() {
    const OPENS: u64 = 1_000_000;
    let (mut swapped, mut refused) = (0, 0);
    for (name, case, fresh) in cases() {
        if !["dlmm-pro-sol-usdc", "dlmm-pro-frontier"].contains(&name.as_str()) {
            continue;
        }
        let key = pool_of(&case);
        let price = open(&fresh, &case);
        let pair = price.pair();
        let rate = 400_000_000u64.to_le_bytes();
        // The mode and its parameters, as the program lays them.
        let timed = |mode: u8, every: u64, cut: u64, steps: u16| {
            let mut fee = [0u8; 32];
            fee[0] = mode;
            fee[1..9].copy_from_slice(&rate);
            fee[9..17].copy_from_slice(&every.to_le_bytes());
            fee[17..25].copy_from_slice(&cut.to_le_bytes());
            fee[25..27].copy_from_slice(&steps.to_le_bytes());
            fee
        };
        let priced = |mode: u8, cut: u64, step: u32, lasts: u32, steps: u16| {
            let mut fee = [0u8; 32];
            fee[0] = mode;
            fee[1..9].copy_from_slice(&rate);
            fee[9..17].copy_from_slice(&cut.to_le_bytes());
            fee[17..21].copy_from_slice(&step.to_le_bytes());
            fee[21..25].copy_from_slice(&lasts.to_le_bytes());
            fee[25..27].copy_from_slice(&steps.to_le_bytes());
            fee
        };
        let fees = [
            timed(0, 0, 0, 0),
            timed(1, 7, 3_000_000, 100),
            timed(2, 7, 300, 100),
            timed(2, 1, 1, u16::MAX),
            timed(2, 1, 9_999, 9),
            timed(1, 0, 1, 5),
            timed(1, 1, 400_000_000, 5),
            priced(3, 3_000_000, 10, 5_000, 100),
            priced(4, 250, 10, 5_000, 100),
            priced(4, 250, 0, 5_000, 100),
        ];
        for (kind, fee) in fees.iter().enumerate() {
            for passed in [-10i64, 0, 6, 7, 350, 699, 700, 5_000, 5_001, 70_000] {
                for (since, risen, only_y) in [
                    (5u64, 0u128, 0u8),
                    (200, 3, 1),
                    (2_000, 40, 0),
                    (3_601, 400, 1),
                ] {
                    let what = format!(
                        "{name}: fee {kind}, {passed} past opening, {since} since the \
                         reference, {risen} bps risen, only y {only_y}"
                    );
                    let now = OPENS.checked_add_signed(passed).unwrap();
                    let mut bench = fresh.clone();
                    at(&mut bench, now + 17, now as i64);
                    write(&mut bench, &key, |data| {
                        data[168..200].copy_from_slice(fee);
                        data[536..544].copy_from_slice(&OPENS.to_le_bytes());
                        // Seconds on one, slots on the other.
                        data[573] = u8::from(since % 2 == 1);
                        data[574] = only_y;
                        let sqrt = u128::from_le_bytes(data[360..376].try_into().unwrap());
                        let moved = sqrt - sqrt / 10_000 * risen;
                        data[344..360].copy_from_slice(&moved.to_le_bytes());
                        // The dynamic part: its parameters, its reference.
                        data[200..204].copy_from_slice(&4_000_000u32.to_le_bytes());
                        data[204..208].copy_from_slice(&20_000u32.to_le_bytes());
                        data[208..210].copy_from_slice(&30u16.to_le_bytes());
                        data[210..212].copy_from_slice(&600u16.to_le_bytes());
                        data[212..214].copy_from_slice(&5_000u16.to_le_bytes());
                        data[216] = 1;
                        data[232..248].copy_from_slice(&moved.to_le_bytes());
                        data[248..256].copy_from_slice(&(now - since - 1).to_le_bytes());
                        data[256..264].copy_from_slice(&(now - since).to_le_bytes());
                        data[264..268].copy_from_slice(&777_777u32.to_le_bytes());
                        data[268..272].copy_from_slice(&123_456u32.to_le_bytes());
                    });
                    for input in [pair.base.mint, pair.quote.mint] {
                        if agree(&bench, &case, &input, 3_000_017, &what) {
                            swapped += 1;
                        } else {
                            refused += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!((swapped, refused), (1060, 540), "swapped, refused by both");
}

/// **Liquidity and limit orders on the same ticks fill in the program's
/// order**: orders a swap began and orders none came to are written on
/// every tick, on the side that sells there, on the other, and alternating.
#[test]
fn orders_among_liquidity_fill_as_the_program_fills_them() {
    let (mut swapped, mut refused) = (0, 0);
    for (name, case, fresh) in cases() {
        if !["dlmm-pro-sol-usdc", "dlmm-pro-frontier", "dlmm-pro-rewards"].contains(&name.as_str())
        {
            continue;
        }
        let key = pool_of(&case);
        let opened = open(&fresh, &case);
        let state = fresh.account(&key).unwrap().data;
        let tick = i32::from_le_bytes(state[560..564].try_into().unwrap());
        let tick_len = if state[575] & 1 == 0 { 160 } else { 192 };
        for (only_y, sides) in [(0u8, 0u8), (1, 0), (0, 1), (1, 2)] {
            let mut bench = fresh.clone();
            write(&mut bench, &key, |data| data[574] = only_y);
            let arrays: Vec<Address> = case
                .accounts
                .iter()
                .filter(|(_, account)| account.data.starts_with(&program::account::TICK_ARRAY))
                .map(|(key, _)| *key)
                .collect();
            let mut nth = 0u64;
            for array in &arrays {
                write(&mut bench, array, |data| {
                    for held in data[64..].chunks_exact_mut(tick_len) {
                        nth += 1;
                        let id = i32::from_le_bytes(held[88..92].try_into().unwrap());
                        let over = id > tick;
                        held[95] = u8::from(match sides {
                            0 => over,
                            1 => !over,
                            _ => nth.is_multiple_of(2),
                        });
                        let (open, begun) = (
                            1_013 * nth,
                            if nth.is_multiple_of(3) { 0 } else { 307 * nth },
                        );
                        held[96..104].copy_from_slice(&open.to_le_bytes());
                        held[104..112].copy_from_slice(&(begun + 99).to_le_bytes());
                        held[112..120].copy_from_slice(&begun.to_le_bytes());
                    }
                });
            }
            let pair = opened.pair();
            for input in [pair.base.mint, pair.quote.mint] {
                for e in 0..28u32 {
                    let amount = 900 * 2u64.pow(e) + u64::from(e);
                    let what =
                        format!("{name}: {amount} of {input}, sides {sides}, only y {only_y}");
                    if agree(&bench, &case, &input, amount, &what) {
                        swapped += 1;
                    } else {
                        refused += 1;
                    }
                }
            }
        }
    }
    assert_eq!((swapped, refused), (548, 124), "swapped, refused by both");
}

/// **What turns swaps off is refused by both**: the pool's own switch, the
/// program's circuit breaker, a point it opens at that has not come, and a
/// rule of opening the program does not know.
#[test]
fn what_turns_swaps_off_is_refused_by_both() {
    let mut both = 0;
    for (name, case, fresh) in cases() {
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let Some((input, amount)) = [pair.quote.mint, pair.base.mint]
            .into_iter()
            .find_map(|input| priced(&fresh, &*pool, &input).map(|(amount, _)| (input, amount)))
        else {
            panic!("{name}: no priced way");
        };
        let mut refuses = |bench: &Bench, code: u32, what: &str| {
            let written = open(bench, &case);
            match quote(
                bench,
                &*written,
                &input,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            ) {
                Err(Refusal::Inactive(_)) => {}
                other => panic!("{name}: {what}: {other:?}"),
            }
            // The leg the pool had before it was written, sent after.
            let mut req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
            req.walk_steps = Some(1);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let mut bench = bench.clone();
            bench
                .fund(
                    &bench.trader.clone(),
                    &input,
                    &leg.input_token_program,
                    amount,
                )
                .unwrap();
            let why = match bench.run(&leg) {
                Err(why) => why,
                Ok(_) => panic!("{name}: {what}: the program swapped"),
            };
            assert!(
                is_the_venues(&why, &program::PROGRAM, code),
                "{name}: {what}: {why}"
            );
            both += 1;
        };
        let mut off = fresh.clone();
        write(&mut off, &key, |data| data[566] |= 1);
        trades_by_its_bytes(&MODULE, &off, &*open(&off, &case), false, &name)
            .unwrap_or_else(|why| panic!("{why}"));
        refuses(&off, NOT_OPEN, "the pool is off");
        let mut broken = fresh.clone();
        breaker(&mut broken, Some(1));
        refuses(
            &broken,
            ACTION_DISABLED,
            "the circuit breaker turned swaps off",
        );

        let state = fresh.account(&key).unwrap().data;
        if state[575] & 2 != 0 {
            let rules = 648 + if state[575] & 1 == 0 { 0 } else { 352 } + 96;
            let later = if state[573] == 0 {
                fresh.clock().slot + 1
            } else {
                fresh.clock().unix_timestamp as u64 + 1
            };
            for (rule, mode) in [(0, 2u8), (16, 2), (0, 3)] {
                let mut bench = fresh.clone();
                write(&mut bench, &key, |data| {
                    data[rules + rule] = mode;
                    data[rules + rule + 1..rules + rule + 6]
                        .copy_from_slice(&later.to_le_bytes()[..5]);
                });
                refuses(&bench, NOT_OPEN, "not open");
                if mode == 2 {
                    write(&mut bench, &key, |data| {
                        data[rules + rule + 1..rules + rule + 6]
                            .copy_from_slice(&(later - 1).to_le_bytes()[..5]);
                    });
                    assert!(agree(&bench, &case, &input, amount, &name), "{name}: open");
                }
            }
        }
    }
    assert_eq!(both, 33, "refused by both");
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, and their images on chain are as long as the module
/// declares them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in cases() {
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
    assert_eq!(images, 45, "images held to the chain's");
    for build in info.proved {
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{} deployed at {}: in the module's `proved`, and no case ran it",
            build.program,
            build.deployed_slot
        );
    }
}

/// **What each recorded pool says before it is opened** holds against
/// the pool opened from it, and the spot answer against its quotes, on
/// every case.
#[test]
fn the_bytes_and_the_spot_answer_hold_on_every_case() {
    let mut held = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let chain = fresh.chain();
        let clock = fresh.clock();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        held += 1;
    }
    assert_eq!(held, 9, "cases held");
}

/// **The circuit breaker turns the swaps off, and nothing else at the
/// pool authority does**: every other action off, none, or lamports there
/// and no breaker, both swap to the atom, each way of every case; swaps
/// off, alone or with every action, both refuse, and a partial fill built
/// before the breaker is refused `ActionDisabled`.
#[test]
fn the_circuit_breaker_alone_turns_the_swaps_off() {
    let (mut swapped, mut refused) = (0, 0);
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        // Red (not shared, the trait's default): each write of that one
        // account opened every pool of the program again.
        assert!(pool.shared(&program::POOL_AUTHORITY), "{name}");
        assert!(!pool.shared(&pool.key()), "{name}");
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, _)) = priced(&fresh, &*pool, &input) else {
                continue;
            };
            for (off, swaps) in [
                (Some(0), true),
                (Some(!1), true),
                (None, true),
                (Some(1), false),
                (Some(u64::MAX), false),
            ] {
                let mut bench = fresh.clone();
                breaker(&mut bench, off);
                let what = format!("{name}: breaker {off:?}");
                // The pool opened before reads it as it is now.
                assert_eq!(priced(&bench, &*pool, &input).is_some(), swaps, "{what}");
                assert_eq!(agree(&bench, &case, &input, amount, &what), swaps, "{what}");
                if swaps {
                    swapped += 1;
                    continue;
                }
                refused += 1;
                match fill_in_part(&fresh, &bench, &*pool, &input, amount, None) {
                    Ok(Err(why)) => assert!(
                        is_the_venues(&why, &program::PROGRAM, ACTION_DISABLED),
                        "{what}: {why}"
                    ),
                    other => panic!("{what}: a partial fill: {other:?}"),
                }
            }
        }
    }
    assert_eq!((swapped, refused), (48, 32), "swapped, refused by both");
}

/// **A partial fill pays what the module quotes for the input it took**:
/// to the atom where it stops at the end of its input or of the arrays
/// its leg names, each way of every case, for the ladder's amounts; where
/// it stops at a tick it names (as far as a thousand ticks from the
/// pool's), at most 4 parts in a million less, the program stopping at
/// that tick's price where an exact input of the same amount goes on to
/// the next atom. A fill that takes too little to buy an atom pays none,
/// and the module has no quote for it.
#[test]
fn a_partial_fill_pays_what_the_module_quotes_for_what_it_took() {
    let mut seen = std::collections::BTreeMap::<&str, u32>::new();
    let mut worst_ppm = 0;
    for (name, case, fresh) in cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let tick = dad_venue_dlmm_pro::DlmmPro::at(pool_of(&case), &fresh.chain())
            .unwrap()
            .state()
            .tick;
        for input in [pair.quote.mint, pair.base.mint] {
            // X in gives Y, and the price falls with the tick.
            let swap_for_y = input == pair.base.mint;
            for amount in LADDER {
                for far in [None, Some(0), Some(1), Some(10), Some(100), Some(1_000)] {
                    let limit = far.map(|far| if swap_for_y { tick - far } else { tick + far });
                    let what = format!("{name}: {amount} of {input}, stopping at {limit:?}");
                    let (taken, paid) =
                        match fill_in_part(&fresh, &fresh, &*pool, &input, amount, limit) {
                            // No array the way it goes: no leg.
                            Err(_) => {
                                *seen.entry("declined").or_default() += 1;
                                continue;
                            }
                            Ok(Err(why)) => panic!("{what}: {why}"),
                            Ok(Ok(filled)) => filled,
                        };
                    if taken == 0 {
                        assert_eq!(paid, 0, "{what}");
                        *seen.entry("nothing").or_default() += 1;
                        continue;
                    }
                    let quoted = quote(&fresh, &*pool, &input, taken, Mode::ExactIn, Walk::WIDEST);
                    if paid == 0 {
                        assert_eq!(quoted, Err(Refusal::NoDepth), "{what}");
                        *seen.entry("no atom").or_default() += 1;
                        continue;
                    }
                    let quoted = quoted
                        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"))
                        .amount;
                    let kind = match limit {
                        None => {
                            assert_eq!(quoted, paid, "{what}: took {taken}");
                            if taken == amount {
                                "whole"
                            } else {
                                "short of arrays"
                            }
                        }
                        Some(_) if quoted == paid => "at a tick, to the atom",
                        Some(_) => {
                            assert!(
                                quoted > paid,
                                "{what}: took {taken}, quoted {quoted}, paid {paid}"
                            );
                            let ppm = (quoted - paid) * 1_000_000 / paid;
                            worst_ppm = worst_ppm.max(ppm);
                            assert!(
                                ppm < 4,
                                "{what}: took {taken}, quoted {quoted}, paid {paid}"
                            );
                            "at a tick, less"
                        }
                    };
                    *seen.entry(kind).or_default() += 1;
                }
            }
        }
    }
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        [
            ("at a tick, less", 53),
            ("at a tick, to the atom", 333),
            ("declined", 36),
            ("no atom", 5),
            ("nothing", 120),
            ("short of arrays", 45),
            ("whole", 56),
        ],
    );
    assert_eq!(
        worst_ppm, 3,
        "the most a fill at a tick paid under the quote"
    );
}
