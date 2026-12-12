//! **The Meteora DAMM v2 module against the DAMM v2 program.**
//!
//! Every recorded pool (each of the three fee modes, flat fees up to 99%,
//! schedules in time, in slots and in price, dynamic fees, the rate
//! limiter, a mint that withholds a transfer fee, a vault that holds
//! several times what the pool tracks) is opened by the module from the
//! bench's accounts. The module quotes, builds, and the program runs what
//! it built with a slippage of zero: a quote one atom above what the
//! program pays reverts, one atom below fails the comparison.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    self, creations, is_an_error_of, is_the_venues, names, one_atom_short, quote, recorded,
    request, swap, swap_alone, trades_by_its_bytes, unaccounted, with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::{
    INSTRUCTIONS_SYSVAR, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_token::compute;
use dad_tx::budget::COMPUTE_UNITS_MOST;
use dad_tx::ix;
use dad_venue::{check, Address, Candidate, Leg, Mode, Pool, Refusal, Role, Venue, Walk};
use dad_venue_meteora_damm_v2::accounts::{BaseFeeMode, CollectFeeMode, PoolState};
use dad_venue_meteora_damm_v2::price::constant_product_sqrt_price;
use dad_venue_meteora_damm_v2::{program, DammV2Pool, MODULE};
use solana_instruction::AccountMeta;

const CASES: &str = "meteora-damm-v2-";

/// The program's own error for a swap past its limit, by its number and
/// the name its log gives it: an output under its minimum, or an input
/// over its maximum (`ExceededSlippage`).
const EXCEEDED_SLIPPAGE: u32 = 6_002;

/// The program's own errors for a pool that does not trade
/// (`PoolDisabled`), for a sum or a difference out of range
/// (`MathOverflow`), and for a swap the rate limiter charges whose
/// transaction it cannot check (`FailToValidateSingleSwapInstruction`).
const POOL_DISABLED: u32 = 6_003;
const MATH_OVERFLOW: u32 = 6_000;
const SINGLE_SWAP_UNCHECKED: u32 = 6_049;
/// And an account the instruction names read-only that the swap writes
/// (`AccountNotMutable`, of the framework the program is written in).
const NOT_MUTABLE: u32 = 3_006;

/// The Token-2022 program's own error for a transfer of a token that does
/// not transfer (`NonTransferable`).
const NON_TRANSFERABLE: u32 = 37;
/// And of a transfer of a mint its issuer has paused (`MintPaused`).
const MINT_PAUSED: u32 = 67;

/// **The bytes of a pool the program reads its swap from**, written into
/// a recorded pool where a proof needs another state: what it tracks of
/// token a and of token b, and the reference and the last update of its
/// dynamic fee.
const TRACKED_A_AT: usize = 680;
const TRACKED_B_AT: usize = 688;
const LAST_UPDATE_AT: usize = 80;
const REFERENCE_AT: usize = 104;
/// And the square-root price in its account.
const SQRT_PRICE_AT: usize = 456;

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

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pool is asked for, each way: from a thousand atoms to
/// fifty SOL or five hundred billion atoms of a coin.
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

fn state(bench: &Bench, key: &Address) -> PoolState {
    PoolState::decode(&bench.account(key).unwrap().data).unwrap()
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

/// What a pool tracks of token b and what its vault of it holds: the two
/// numbers a fee in token b moves apart.
fn token_b(bench: &Bench, key: &Address) -> (i128, i128) {
    let pool = state(bench, key);
    (
        i128::from(pool.token_b_amount),
        i128::from(balance(bench, &pool.token_b_vault)),
    )
}

fn token_a(bench: &Bench, key: &Address) -> (i128, i128) {
    let pool = state(bench, key);
    (
        i128::from(pool.token_a_amount),
        i128::from(balance(bench, &pool.token_a_vault)),
    )
}

/// **The fee a swap was charged, as the pool's own accounts show it.** The
/// vault of the token the fee is taken in moves by what the trader sent or
/// received; what the pool tracks of it moves by what priced the swap. The
/// difference stays in the vault: it is the fee, less the share of it a
/// compounding pool puts back into what it tracks.
fn fee_shown(
    before: (i128, i128),
    after: (i128, i128),
    pool: &PoolState,
    fee: u64,
) -> (i128, i128) {
    let kept_apart = (after.1 - before.1) - (after.0 - before.0);
    (kept_apart, kept(pool, fee))
}

/// What of a fee stays in the vault apart from what the pool tracks: all
/// of it, less the share a compounding pool puts back into what it
/// tracks.
fn kept(pool: &PoolState, fee: u64) -> i128 {
    let protocol = u128::from(fee) * u128::from(pool.protocol_fee_percent) / 100;
    let compounded = (u128::from(fee) - protocol) * u128::from(pool.compounding_fee_bps) / 10_000;
    i128::from(fee) - compounded as i128
}

/// **What every swap is held to** ([`proof::holds`]), **and what a swap of
/// this venue is held to besides**: its leg declares no less than its
/// swap burnt, and each of its transfers burnt no more than its mint's
/// number. The number is the swap's own, with nothing in it for what a
/// caller sends beside the swap, and nothing missing from it.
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
            "the swap burnt {burnt} compute units, and its leg declares {declared}"
        ));
    }
    transfers_burn_what_their_mints_say(bench, pool, req, ran)
}

/// **The two transfers of a swap burnt no more than what `dad-token`
/// reads off their mints.** A swap moves the input from the trader's
/// account to the pool's vault and then the output from the other vault
/// to the recipient's, each with a call of its mint's token program, and
/// calls no token program else. A transfer under SPL Token burns its
/// mint's number to the unit; under Token-2022 no more, and less where an
/// account carries fewer extensions than an associated account does: the
/// pool's vaults are its own. A swap too small to pay an atom still calls
/// the token program for its output, a transfer of nothing, which no
/// number declares: of wrapped SOL it burns 122 units, 10 more than one
/// of an atom or more; the leg's own number has room for it.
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
    if calls.len() != declared.len() {
        return Err(format!(
            "the swap made {} calls of a token program, and its leg declares two transfers",
            calls.len()
        ));
    }
    let nothing_out = ran.outcome.token_delta(&ran.leg.destination) == 0;
    for (at, ((program, burnt), (its, number))) in calls.iter().zip(declared).enumerate() {
        let of_nothing = at == 1 && nothing_out;
        let held = *program == its
            && (of_nothing
                || if its == TOKEN_2022_PROGRAM {
                    *burnt <= number
                } else {
                    *burnt == number
                });
        if !held {
            return Err(format!(
                "a transfer under {program} burnt {burnt}, and its mint's number under {its} is \
                 {number}"
            ));
        }
    }
    Ok(())
}

/// What a swap did, held to its quote and to what every swap is held to.
struct Done {
    received: u64,
    paid: u64,
    units: u64,
    /// What the leg declared its swap at.
    declared: u32,
}

/// **A swap at zero slippage, held to the module's quote**: with the
/// input pinned the destination receives the quote to the atom and the
/// source loses the amount; with the output pinned the destination
/// receives the amount and the source loses the quote. The limit the leg
/// wrote is the request's, the fee the quote states is the one the pool's
/// accounts show, and everything a swap is held to holds.
fn held(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Done {
    let pool = open(bench, case);
    let key = pool.key();
    let pair = pool.pair();
    let what = format!("{name}: {amount} of {input}, {mode:?}");
    let quoted = quote(bench, &*pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let req = request(bench, &*pool, input, amount_in, amount_out, mode);
    one_atom_short(bench, &*pool, &req, EXCEEDED_SLIPPAGE)
        .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let on_chain = state(bench, &key);
    let fee_in_b = quoted.fee_mint == pair.quote.mint;
    let side = |bench: &Bench| {
        if fee_in_b {
            token_b(bench, &key)
        } else {
            token_a(bench, &key)
        }
    };
    let before = side(bench);
    let ran = swap(bench, &*pool, &req)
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
    // The fee, in the token the quote names: one of the pool's two.
    assert!(
        quoted.fee_mint == pair.quote.mint || quoted.fee_mint == pair.base.mint,
        "{what}"
    );
    let (shown, stated) = fee_shown(before, side(bench), &on_chain, quoted.fee_amount);
    assert_eq!(shown, stated, "{what}: the fee the pool's accounts show");
    Done {
        received: received as u64,
        paid: paid as u64,
        units: ran.leg_units(),
        declared: ran.leg.compute_units,
    }
}

/// **A swap the module refuses is one the program refuses**, with an error
/// of its own: the same swap, built for one atom out, is sent all the
/// same. `None` where the module builds no leg for it either.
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

/// Sets the bench's clock to `slot` and `unix_timestamp`.
fn set_clock(bench: &mut Bench, slot: u64, unix_timestamp: i64) {
    let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
    clock.slot = slot;
    clock.unix_timestamp = unix_timestamp;
    bench.svm.set_sysvar(&clock);
}

/// A swap each way at the largest size of the ladder the pool prices,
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
            assert!(amount >= 1_000_000_000, "{name}: {amount} of {input}");
            let mut bench = bench.clone();
            held(name, case, &mut bench, &input, amount, Mode::ExactIn);
            ran += 1;
        }
    }
    ran
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets and in each mode, was recorded or was asked for at
/// the slot and found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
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
    assert_eq!((read, named), (64, 10_752), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool; and where the module has no number, the
/// program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused, mut no_leg) = (0, 0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    // The closest a swap's burn came to what its leg declared, in
    // thousandths of it and in units.
    let (mut closest, mut least_room) = (0, u64::MAX);
    for (name, case, fresh) in recorded(CASES) {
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
                        closest = closest.max(done.units * 1_000 / u64::from(done.declared));
                        least_room = least_room.min(u64::from(done.declared) - done.units);
                        println!(
                            "{name}: {amount} of {input}: {} out, burnt {}",
                            done.received, done.units
                        );
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth | Refusal::Unsupported(_)) => {
                        match refused_by_both(&case, &fresh, &input, amount) {
                            Some(why) => {
                                println!("{name}: {amount} of {input}: refused by both ({why})");
                                refused += 1;
                            }
                            None => no_leg += 1,
                        }
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
        // What the descriptor says of the venue holds on a swap of each
        // side that the pool prices.
        for input in [pair.quote.mint, pair.base.mint] {
            let (amount, quoted) = priced(&fresh, &*pool, &input)
                .unwrap_or_else(|| panic!("{name}: no swap of {input} has a price"));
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
    println!(
        "a swap burnt {least} to {most} compute units, {closest}\u{2030} of what its leg declared \
         at the closest, {least_room} under it"
    );
    assert_eq!(
        (ran_all, refused, no_leg),
        (171, 21, 0),
        "swaps to the atom, refused by both, with no leg either"
    );
    // The numbers of a leg are the most a swap burnt at the largest
    // numbers a chain can hold, and a hundred: a swap of the sizes people
    // trade comes some thousands of units under its number.
    assert_eq!(
        (least, most, closest, least_room),
        (13_440, 27_218, 900, 2_046),
        "the least and the most a swap burnt, and the closest to its leg's number, in \
         thousandths and in units"
    );
}

/// **A pool takes an input up to the amount the module says, to the
/// atom.** The largest input the module prices is found by asking it: the
/// program runs it and pays the quote to the atom, and one atom more,
/// which the module refuses, the program refuses. A pool that prices the
/// largest amount asked has no such edge within it.
#[test]
fn the_last_input_a_pool_takes_is_the_modules_to_the_atom() {
    /// The largest input asked: a quarter of the most a balance can be.
    const MOST: u64 = u64::MAX / 4;
    let (mut edges, mut without) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let has_price = |amount: u64| {
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_ok()
            };
            if has_price(MOST) {
                without += 1;
                continue;
            }
            let (mut last, _) = priced(&fresh, &*pool, &input)
                .unwrap_or_else(|| panic!("{name}: no swap of {input} has a price"));
            let mut first_refused = MOST;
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
            let why = refused_by_both(&case, &fresh, &input, first_refused)
                .unwrap_or_else(|| panic!("{name}: no leg for {first_refused} of {input}"));
            println!(
                "{name}: {input}: {last} pays {}, {first_refused} is refused by both ({why})",
                done.received
            );
            edges += 1;
        }
    }
    assert_eq!(
        (edges, without),
        (3, 29),
        "edges held to the atom, ways with none"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, each way.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let key = pool.key();
        let pair = pool.pair();
        let on_chain = state(&fresh, &key);
        // What the pool tracks of each token: an output is asked from an
        // atom to all but an atom of it.
        for (input, tracked) in [
            (pair.quote.mint, on_chain.token_a_amount),
            (pair.base.mint, on_chain.token_b_amount),
        ] {
            for want in [1, tracked / 1_000_000, tracked / 1_000, tracked / 7] {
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
                    Err(Refusal::NoDepth | Refusal::Unsupported(_)) => refused += 1,
                    Err(other) => panic!("{name}: {want} out for {input}: {other}"),
                }
            }
        }
    }
    assert_eq!((ran_all, refused), (127, 1), "pinned swaps, with no price");
}

/// **A leg for another wallet pays that wallet**, each way: the program
/// pays into the token account its instruction names, whoever owns it.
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
            let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            req.recipient = ANOTHER;
            one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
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
            paid_all += 1;
        }
    }
    assert_eq!(paid_all, 28, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's, and the two of them are the
/// only signers. A swap creates nothing and extends nothing: the leg
/// declares no rent, and the trader's lamports do not move.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let amount = 2_000_000;
            if quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_err() {
                continue;
            }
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
    assert_eq!(ran_all, 28, "swaps another wallet paid for");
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
        (56, 8),
        "legs run with another input, without a price"
    );
}

/// **A pool prices on what it tracks, not on what its vaults hold.** The
/// recorded pool charges half of every swap and its vault of token b holds
/// more than three times what the pool tracks of it: the fees nobody
/// collected. Its swaps pay the module's quote to the atom, which a price
/// on the vault's balance would not be; an output of all the pool tracks
/// of token b, which the vault could pay three times over, has no price
/// and is refused by the program; and tokens sent to the vault change
/// neither the quote nor what the program pays.
#[test]
fn a_pool_prices_on_what_it_tracks_and_not_on_its_vaults() {
    let name = "meteora-damm-v2-high-fee";
    let (_, case, fresh) = recorded(name).remove(0);
    let pool = open(&fresh, &case);
    let key = pool.key();
    let pair = pool.pair();
    let on_chain = state(&fresh, &key);
    let (tracked, vault) = token_b(&fresh, &key);
    assert!(vault > 3 * tracked, "{vault} against {tracked}");
    assert_eq!(on_chain.base_fee.cliff_fee_numerator, 500_000_000);
    assert_eq!(
        CollectFeeMode::of(on_chain.collect_fee_mode),
        Some(CollectFeeMode::OnlyB)
    );
    // What the module says the pool tracks is what its account says.
    let typed = DammV2Pool::at(key, &fresh.chain()).unwrap();
    let reserves = typed.tracked_reserves().unwrap();
    assert_eq!(
        (i128::from(reserves.b), reserves.a),
        (tracked, on_chain.token_a_amount)
    );
    // Half of every swap, either way.
    for input in [pair.base.mint, pair.quote.mint] {
        assert_eq!(
            typed.fee_bps(&input, &fresh.clock()),
            Ok(Some(5_000)),
            "{input}"
        );
    }
    // Every size, each way and in each mode, to the atom: half of what a
    // sale of token a earns is the fee, in token b.
    let mut ran_all = 0;
    for amount in LADDER {
        for input in [pair.base.mint, pair.quote.mint] {
            if quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_err() {
                continue;
            }
            let quoted =
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
            assert_eq!(quoted.fee_mint, pair.quote.mint);
            if input == pair.base.mint {
                assert!(
                    quoted.fee_amount.abs_diff(quoted.amount) <= 1,
                    "{quoted:?}: the fee is the other half"
                );
            }
            let mut bench = fresh.clone();
            held(name, &case, &mut bench, &input, amount, Mode::ExactIn);
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 9, "swaps on the pool");
    // More of token b than the pool tracks, and less than its vault
    // holds: no price, and the program does not pay it out of the vault.
    let over = u64::try_from(tracked).unwrap() + 1;
    assert!(i128::from(over) < vault);
    for want in [
        u64::try_from(tracked).unwrap(),
        over,
        u64::try_from(vault).unwrap() / 2,
    ] {
        assert_eq!(
            quote(
                &fresh,
                &*pool,
                &pair.base.mint,
                want,
                Mode::ExactOut,
                Walk::WIDEST
            ),
            Err(Refusal::NoDepth),
            "{want}"
        );
        let mut bench = fresh.clone();
        let req = request(
            &bench,
            &*pool,
            &pair.base.mint,
            u64::MAX / 4,
            want,
            Mode::ExactOut,
        );
        let sent = swap(&mut bench, &*pool, &req).unwrap();
        let why = sent
            .outcome
            .err()
            .unwrap_or_else(|| panic!("the program paid {want} out of its vault"));
        assert!(
            is_the_venues(&why, &program::PROGRAM, MATH_OVERFLOW),
            "{want}: {why}"
        );
    }
    // Tokens sent to the vault are nobody's reserve: the same quote, and
    // the program pays it.
    let mut gifted = fresh.clone();
    let mut account = gifted.account(&on_chain.token_b_vault).unwrap();
    let held_now = u64::from_le_bytes(account.data[64..72].try_into().unwrap());
    account.data[64..72].copy_from_slice(&(held_now + 7_000_000_000).to_le_bytes());
    account.lamports += 7_000_000_000;
    gifted
        .svm
        .set_account(on_chain.token_b_vault, account)
        .unwrap();
    for input in [pair.base.mint, pair.quote.mint] {
        let amount = 1_000_000_000;
        assert_eq!(
            quote(
                &gifted,
                &*open(&gifted, &case),
                &input,
                amount,
                Mode::ExactIn,
                Walk::WIDEST
            ),
            quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST),
        );
        let mut bench = gifted.clone();
        held(name, &case, &mut bench, &input, amount, Mode::ExactIn);
    }
}

/// **What a pool tells as its own type is what the program prices on and
/// charges**, on every recorded pool, by a swap each way at the largest
/// size of the ladder it prices.
///
/// - What the pool tracks, as [`DammV2Pool::tracked_reserves`] tells it,
///   moved by what the swap put into each vault or took out of it, less
///   the fee kept apart in the vault, is what the program wrote after the
///   swap.
/// - The fee the program charged, as the pool's own accounts show it, is
///   [`DammV2Pool::fee_numerator`] of what it is taken on, over 10⁹ and
///   rounded up: of what reached the vault, where the fee is taken from
///   the input; of what the curve paid before the fee, where it is taken
///   from the output. And it is inside the basis point
///   [`DammV2Pool::fee_bps`] tells, the one above the rate.
#[test]
fn a_pool_tells_what_the_program_prices_on_and_charges() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let typed = DammV2Pool::at(key, &fresh.chain()).unwrap();
        let tracked = typed.tracked_reserves().unwrap();
        let on_chain = state(&fresh, &key);
        let vaults = |bench: &Bench| {
            (
                i128::from(balance(bench, &on_chain.token_a_vault)),
                i128::from(balance(bench, &on_chain.token_b_vault)),
            )
        };
        let clock = fresh.clock();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            let Some(amount) = LADDER.into_iter().rev().find(|amount| {
                quote(&fresh, &*pool, &input, *amount, Mode::ExactIn, Walk::WIDEST).is_ok()
            }) else {
                continue;
            };
            let quoted =
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
            let before = vaults(&fresh);
            let mut bench = fresh.clone();
            held(&name, &case, &mut bench, &input, amount, Mode::ExactIn);
            let after = state(&bench, &key);
            let moved = vaults(&bench);
            let (put_a, put_b) = (moved.0 - before.0, moved.1 - before.1);
            // The fee kept apart in the vault of the token it is taken in.
            let fee_in_a = quoted.fee_mint == pair.base.mint;
            let kept = kept(&on_chain, quoted.fee_amount);
            let (kept_a, kept_b) = if fee_in_a { (kept, 0) } else { (0, kept) };
            assert_eq!(
                (
                    i128::from(after.token_a_amount),
                    i128::from(after.token_b_amount)
                ),
                (
                    i128::from(tracked.a) + put_a - kept_a,
                    i128::from(tracked.b) + put_b - kept_b
                ),
                "{what}: what the program tracks after the swap"
            );
            // The fee, against the rate the pool tells at the clock: none
            // of the recorded pools is inside a rate limiter's window,
            // where the rate depends on the size.
            let rate = typed
                .fee_numerator(&input, &clock)
                .unwrap()
                .expect("a rate");
            let bps = typed.fee_bps(&input, &clock).unwrap().expect("a rate");
            let fee = u128::from(quoted.fee_amount);
            let taken_on = if quoted.fee_mint == input {
                // What reached the vault of the input.
                if fee_in_a {
                    put_a
                } else {
                    put_b
                }
            } else {
                // What the curve paid before the fee: what left the vault
                // of the output, and the fee, which stayed in it.
                -(if fee_in_a { put_a } else { put_b }) + i128::from(quoted.fee_amount)
            } as u128;
            assert_eq!(
                fee,
                (taken_on * u128::from(rate)).div_ceil(1_000_000_000),
                "{what}: the fee of {taken_on} at {rate} over 10^9"
            );
            assert!(
                fee * 10_000 <= taken_on * u128::from(bps) + 9_999
                    && fee * 10_000 > taken_on * u128::from(bps - 1),
                "{what}: a fee of {fee} on {taken_on} at {bps} bps"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 32, "swaps held to what the pool tells");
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
    assert_eq!(images, 64, "images held to the chain's");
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

/// **A fee on a schedule steps down with the clock.** Each recorded
/// schedule has run out: its start is written at the bench's own point, so
/// that it starts over, and the clock is moved through it. At every stop
/// the module's fee is the one the program charges, to the atom of a swap
/// each way: at the start the cliff, a point before a period ends the fee
/// of that period, at the point it ends the next one, and after the last
/// period the same fee for ever. A schedule counted in slots does not move
/// with the seconds, nor one counted in seconds with the slots.
#[test]
fn a_fee_schedule_steps_down_with_the_clock() {
    let mut ran_all = 0;
    for (name, by_slot) in [
        ("meteora-damm-v2-schedule-exponential-slot", true),
        ("meteora-damm-v2-schedule-exponential-time", false),
        ("meteora-damm-v2-schedule-linear-slot", true),
        ("meteora-damm-v2-schedule-linear-time", false),
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        assert_eq!(on_chain.activation_type == 0, by_slot, "{name}");
        let periods = u64::from(on_chain.base_fee.first_factor);
        let frequency = on_chain.base_fee.second_factor;
        assert!(periods > 2 && frequency > 0, "{name}");
        let start = fresh.clock();
        let now = if by_slot {
            start.slot
        } else {
            start.unix_timestamp as u64
        };
        // As recorded the schedule is over.
        assert!(
            (now - on_chain.activation_point) / frequency >= periods,
            "{name}"
        );
        let mut written = fresh.clone();
        write(&mut written, &key, 472, &now.to_le_bytes());
        let input = open(&written, &case).pair().quote.mint;
        let fee_at = |points: u64| {
            let mut bench = written.clone();
            if by_slot {
                // The seconds stay where they are.
                set_clock(&mut bench, start.slot + points, start.unix_timestamp);
            } else {
                set_clock(&mut bench, start.slot, start.unix_timestamp + points as i64);
            }
            let fee = DammV2Pool::at(key, &bench.chain())
                .unwrap()
                .fee_numerator(&input, &bench.clock())
                .unwrap()
                .expect("a schedule in time does not depend on the size");
            (fee, each_way(name, &case, &bench))
        };
        let mut fees = Vec::new();
        for points in [
            0,
            frequency - 1,
            frequency,
            2 * frequency - 1,
            2 * frequency,
            (periods - 1) * frequency,
            periods * frequency - 1,
            periods * frequency,
            (periods + 9) * frequency,
        ] {
            let (fee, ran) = fee_at(points);
            assert!(ran > 0, "{name}: no swap at {points}");
            ran_all += ran;
            fees.push(fee);
        }
        println!("{name}: {fees:?}");
        // A period lasts to its last point, and the next one starts on
        // the point after: three fees in the first five stops, each under
        // the one before.
        assert_eq!((fees[0], fees[2]), (fees[1], fees[3]), "{name}");
        assert!(fees[0] > fees[2] && fees[2] > fees[4], "{name}: {fees:?}");
        // The last step is taken at the last period, and none after it.
        assert!(fees[5] == fees[6] && fees[6] > fees[7], "{name}: {fees:?}");
        assert_eq!(fees[7], fees[8], "{name}");
        // The other unit of the clock is nothing to it.
        let mut bench = written.clone();
        if by_slot {
            set_clock(
                &mut bench,
                start.slot,
                start.unix_timestamp + 10 * frequency as i64,
            );
        } else {
            set_clock(
                &mut bench,
                start.slot + 10 * frequency,
                start.unix_timestamp,
            );
        }
        let typed = DammV2Pool::at(key, &bench.chain()).unwrap();
        assert_eq!(
            typed.fee_numerator(&input, &bench.clock()),
            Ok(Some(fees[0])),
            "{name}"
        );
        ran_all += each_way(name, &case, &bench);
    }
    assert_eq!(ran_all, 80, "swaps along the schedules");
}

/// **A fee on a schedule in price steps down as the price rises** from
/// the one the pool was made at, until the schedule expires. The start of
/// each recorded schedule is written at the bench's own point, and the
/// price it counts from is written so that the pool stands at a chosen
/// step: at each the module's fee is the program's, to the atom of a swap
/// each way.
#[test]
fn a_fee_schedule_in_price_steps_down_as_the_price_rises() {
    let mut ran_all = 0;
    for name in [
        "meteora-damm-v2-price-schedule",
        "meteora-damm-v2-price-schedule-both-token",
        "meteora-damm-v2-compounding-price-schedule",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        assert!(matches!(on_chain.base_fee.mode, 3 | 4), "{name}");
        let periods = u128::from(on_chain.base_fee.first_factor);
        let (step_bps, lasts) = on_chain.base_fee.second_factor_halves();
        let clock = fresh.clock();
        let now = if on_chain.activation_type == 0 {
            clock.slot
        } else {
            clock.unix_timestamp as u64
        };
        let input = open(&fresh, &case).pair().quote.mint;
        let fee_of = |bench: &Bench| {
            DammV2Pool::at(key, &bench.chain())
                .unwrap()
                .fee_numerator(&input, &bench.clock())
                .unwrap()
                .unwrap()
        };
        // The price the pool was made at, written so that the price now
        // is `steps` steps and a little over it.
        let at_step = |steps: u128| {
            let mut bench = fresh.clone();
            write(&mut bench, &key, 472, &now.to_le_bytes());
            let risen = 10_000 + u128::from(step_bps) * steps + u128::from(step_bps) / 2;
            let made_at = on_chain.sqrt_price / risen * 10_000;
            write(&mut bench, &key, 152, &made_at.to_le_bytes());
            bench
        };
        let mut fees = Vec::new();
        for steps in [0, 1, 2, periods - 1, periods, periods + 7] {
            let bench = at_step(steps);
            let ran = each_way(name, &case, &bench);
            assert!(ran > 0, "{name}: no swap at step {steps}");
            ran_all += ran;
            fees.push(fee_of(&bench));
        }
        println!("{name}: {fees:?}");
        assert_eq!(fees[0], on_chain.base_fee.cliff_fee_numerator, "{name}");
        assert!(
            fees[0] > fees[1] && fees[1] > fees[2] && fees[2] > fees[3] && fees[3] > fees[4],
            "{name}: {fees:?}"
        );
        assert_eq!(fees[4], fees[5], "{name}");
        // A step is taken at the price that has risen by it, to the atom
        // of the price the pool was made at: one atom above that price
        // the pool is still a step behind.
        let scale = 10_000 + u128::from(step_bps);
        let (at_it, short_of_it) = (
            on_chain.sqrt_price * 10_000 / scale,
            (on_chain.sqrt_price * 10_000).div_ceil(scale),
        );
        assert_eq!(short_of_it, at_it + 1, "{name}");
        let mut edge = Vec::new();
        for made_at in [short_of_it, at_it] {
            let mut bench = fresh.clone();
            write(&mut bench, &key, 472, &now.to_le_bytes());
            write(&mut bench, &key, 152, &made_at.to_le_bytes());
            ran_all += each_way(name, &case, &bench);
            edge.push(fee_of(&bench));
        }
        assert_eq!(edge, [fees[0], fees[1]], "{name}");
        // A price under the one the pool was made at is no step at all.
        let mut under = at_step(0);
        write(
            &mut under,
            &key,
            152,
            &(on_chain.sqrt_price + 1).to_le_bytes(),
        );
        assert_eq!(fee_of(&under), fees[0], "{name}");
        ran_all += each_way(name, &case, &under);
        // Past its duration the schedule is at its last step, whatever
        // the price: the point after the last one, and not the last one.
        let mut expired = at_step(0);
        let mut last = at_step(0);
        if on_chain.activation_type == 0 {
            set_clock(
                &mut last,
                clock.slot + u64::from(lasts),
                clock.unix_timestamp,
            );
            set_clock(
                &mut expired,
                clock.slot + u64::from(lasts) + 1,
                clock.unix_timestamp,
            );
        } else {
            set_clock(
                &mut last,
                clock.slot,
                clock.unix_timestamp + i64::from(lasts),
            );
            set_clock(
                &mut expired,
                clock.slot,
                clock.unix_timestamp + i64::from(lasts) + 1,
            );
        }
        assert_eq!(
            (fee_of(&last), fee_of(&expired)),
            (fees[0], fees[4]),
            "{name}"
        );
        ran_all += each_way(name, &case, &last) + each_way(name, &case, &expired);
    }
    assert_eq!(ran_all, 66, "swaps along the schedules in price");
}

/// **A dynamic fee is the one of the accumulator the pool holds**, and a
/// swap moves it: three swaps one after the other, each way, each priced
/// on the pool the swap before left, with the clock moved between them
/// inside the filter period, past it, and past the decay period.
#[test]
fn a_dynamic_fee_follows_the_swaps_and_the_clock() {
    let (mut ran_all, mut moved, mut risen) = (0, 0, 0);
    for name in [
        "meteora-damm-v2-dynamic-fee",
        "meteora-damm-v2-compounding-dynamic",
        "meteora-damm-v2-transfer-fee",
        "meteora-damm-v2-schedule-exponential-slot",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let dynamic = on_chain.dynamic_fee.expect("a pool with a dynamic fee");
        let pair = open(&fresh, &case).pair();
        let decay = u32::from(u16::from_le_bytes(
            fresh.account(&key).unwrap().data[76..78]
                .try_into()
                .unwrap(),
        ));
        let filter = u32::from(dynamic.filter_period);
        assert!(filter > 0 && decay > filter, "{name}");
        // A twentieth of what the pool tracks of the token that goes in:
        // a swap that moves the price by bins, and the accumulator with
        // it.
        let size = |input: &Address, bench: &Bench| {
            let now = state(bench, &key);
            if *input == pair.quote.mint {
                now.token_b_amount / 20
            } else {
                now.token_a_amount / 20
            }
        };
        let base = on_chain.base_fee.cliff_fee_numerator;
        for waits in [
            [0, 0, 0],
            [filter - 1, 1, 1],
            [filter, filter, decay],
            [decay, 1, decay + 1],
        ] {
            let mut bench = fresh.clone();
            let mut fees = Vec::new();
            for (i, wait) in waits.into_iter().enumerate() {
                bench.advance(wait);
                let input = if i % 2 == 0 {
                    pair.quote.mint
                } else {
                    pair.base.mint
                };
                let amount = size(&input, &bench);
                let pool = open(&bench, &case);
                if quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_err() {
                    continue;
                }
                fees.push(
                    DammV2Pool::at(key, &bench.chain())
                        .unwrap()
                        .fee_numerator(&input, &bench.clock())
                        .unwrap()
                        .unwrap(),
                );
                held(name, &case, &mut bench, &input, amount, Mode::ExactIn);
                ran_all += 1;
            }
            println!("{name}: waits {waits:?}: fees {fees:?}");
            moved += u32::from(fees.windows(2).any(|pair| pair[0] != pair[1]));
            risen += u32::from(fees.iter().skip(1).any(|fee| *fee > base));
        }
    }
    // The fee moved between two swaps of a sequence, and a swap after a
    // swap was charged more than the base fee: the accumulator the first
    // one left.
    assert_eq!(
        (moved, risen),
        (12, 8),
        "sequences whose fee moved, and rose"
    );
    assert_eq!(ran_all, 48, "swaps one after the other");
}

/// **A pool that does not trade has no quote and no leg, and the program
/// refuses its swaps** with its own error for it: one written disabled,
/// by each status but the one that trades (1, 2, 3 and the last a byte
/// can be), and one whose opening is written a point ahead of the clock.
/// At the point it opens, it trades.
#[test]
fn a_pool_that_is_disabled_or_not_open_yet_is_refused_by_both() {
    let mut refused = 0;
    for name in ["meteora-damm-v2-only-b", "meteora-damm-v2-compounding"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let clock = fresh.clock();
        let now = if on_chain.activation_type == 0 {
            clock.slot
        } else {
            clock.unix_timestamp as u64
        };
        let status = |byte: u8| {
            let mut disabled = fresh.clone();
            write(&mut disabled, &key, 481, &[byte]);
            (format!("status {byte}"), disabled, false)
        };
        let mut ahead = fresh.clone();
        write(&mut ahead, &key, 472, &(now + 1).to_le_bytes());
        let closed_states = [
            status(1),
            status(2),
            status(3),
            status(255),
            ("not open yet".to_string(), ahead, true),
        ];
        // Whether each trades by its bytes: a status stops it, a point it
        // opens at is the clock's.
        trades_by_its_bytes(&MODULE, &fresh, &*pool, true, name)
            .unwrap_or_else(|why| panic!("{why}"));
        for (how, written, trades) in &closed_states {
            let closed = open(written, &case);
            trades_by_its_bytes(&MODULE, written, &*closed, *trades, how)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            for input in [pair.quote.mint, pair.base.mint] {
                let what = format!("{name}, {how}: {input}");
                let (amount, _) = priced(&fresh, &*pool, &input).unwrap();
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let quoted = quote(written, &*closed, &input, amount, mode, Walk::WIDEST);
                    assert!(
                        matches!(quoted, Err(Refusal::Inactive(_))),
                        "{what}: {quoted:?}"
                    );
                }
                let req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
                assert!(
                    closed
                        .leg(&req, &written.chain(), &written.clock())
                        .is_err(),
                    "{what}: a leg"
                );
                // The leg as it is built while the pool trades, sent to
                // the pool that does not.
                let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                let mut bench = written.clone();
                let side = pair.side(&input).unwrap();
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
                let why = bench
                    .run(&leg)
                    .err()
                    .unwrap_or_else(|| panic!("{what}: the program ran it"));
                assert!(
                    is_the_venues(&why, &program::PROGRAM, POOL_DISABLED),
                    "{what}: {why}"
                );
                println!("{what}: refused by both ({why})");
                refused += 1;
            }
        }
        // Written to open at this very point, it trades.
        let mut opening = fresh.clone();
        write(&mut opening, &key, 472, &now.to_le_bytes());
        assert_eq!(each_way(name, &case, &opening), 2, "{name}");
    }
    assert_eq!(refused, 20);
}

/// **Inside the rate limiter's window a swap that gives token b has no
/// quote and no leg.** The window is written open at the bench's point.
/// The swaps that give token a are charged the base fee, there as outside
/// it, and pay the quote to the atom; at the point after the window, both
/// ways do.
///
/// Why: such a swap's fee is a function of its size, which the module
/// does not compute, and the program takes the swap only with the
/// instructions sysvar as a fifteenth account, and only where no
/// instruction before it in the transaction names the pool. The leg the
/// module builds outside the window, sent inside it, is refused with the
/// program's own error for it; with the sysvar named it runs; after a swap
/// of the same pool in the same transaction it is refused again, and
/// before one it runs.
#[test]
fn the_rate_limiter_leaves_no_quote_to_the_swaps_it_charges() {
    let name = "meteora-damm-v2-rate-limiter";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    assert_eq!(on_chain.base_fee.mode, 2);
    let (duration, _) = on_chain.base_fee.second_factor_halves();
    let clock = fresh.clock();
    assert_eq!(on_chain.activation_type, 1, "{name}: counted in seconds");
    let now = clock.unix_timestamp as u64;
    let pair = open(&fresh, &case).pair();
    let typed = |bench: &Bench| DammV2Pool::at(key, &bench.chain()).unwrap();
    // As recorded, the window is long over: the base fee both ways.
    let flat = typed(&fresh)
        .fee_numerator(&pair.quote.mint, &clock)
        .unwrap();
    assert!(flat.is_some());
    assert_eq!(each_way(name, &case, &fresh), 2);

    let mut inside = fresh.clone();
    write(&mut inside, &key, 472, &now.to_le_bytes());
    let mut last = inside.clone();
    set_clock(
        &mut last,
        clock.slot,
        clock.unix_timestamp + i64::from(duration),
    );
    let mut after = inside.clone();
    set_clock(
        &mut after,
        clock.slot,
        clock.unix_timestamp + i64::from(duration) + 1,
    );
    for bench in [&inside, &last] {
        let pool = open(bench, &case);
        let limited = typed(bench);
        assert_eq!(
            limited.fee_numerator(&pair.quote.mint, &bench.clock()),
            Ok(None)
        );
        assert_eq!(limited.fee_bps(&pair.quote.mint, &bench.clock()), Ok(None));
        assert_eq!(
            limited.fee_numerator(&pair.base.mint, &bench.clock()),
            Ok(flat)
        );
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let quoted = quote(
                bench,
                &*pool,
                &pair.quote.mint,
                1_000_000,
                mode,
                Walk::WIDEST,
            );
            assert!(matches!(quoted, Err(Refusal::Unsupported(_))), "{quoted:?}");
        }
        let req = request(bench, &*pool, &pair.quote.mint, 1_000_000, 1, Mode::ExactIn);
        assert!(pool.leg(&req, &bench.chain(), &bench.clock()).is_err());
        // The other way trades, at the base fee.
        assert_eq!(each_way(name, &case, bench), 1);
    }
    // The module's legs, built outside the window: a swap that gives
    // token b, and one that gives token a.
    let pool = open(&fresh, &case);
    let (amount_a, _) = priced(&fresh, &*pool, &pair.base.mint).unwrap();
    let legs = [(pair.quote.mint, 1_000_000), (pair.base.mint, amount_a)].map(|(input, amount)| {
        let req = request(&fresh, &*pool, &input, amount, 0, Mode::ExactIn);
        pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap()
    });
    let [gives_b, gives_a] = &legs;
    let mut with_sysvar = gives_b.clone();
    with_sysvar
        .swap
        .accounts
        .push(AccountMeta::new_readonly(INSTRUCTIONS_SYSVAR, false));
    let funded = || {
        let mut bench = inside.clone();
        let trader = bench.trader;
        for (side, amount) in [(&pair.quote, 1_000_000), (&pair.base, amount_a)] {
            bench
                .fund(&trader, &side.mint, &side.token_program, amount)
                .unwrap();
        }
        bench.create_token_accounts(gives_b).unwrap();
        bench
    };
    let limited = |why: &str| is_the_venues(why, &program::PROGRAM, SINGLE_SWAP_UNCHECKED);
    let why = funded().run(gives_b).unwrap_err();
    assert!(limited(&why), "the leg as built: {why}");
    funded()
        .run(&with_sysvar)
        .unwrap_or_else(|why| panic!("with the sysvar: {why}"));
    let both = |first: &Leg, second: &Leg| {
        funded().send(&[
            ix::compute_unit_limit(COMPUTE_UNITS_MOST),
            first.swap.clone(),
            second.swap.clone(),
        ])
    };
    let why = both(gives_a, &with_sysvar).unwrap_err();
    assert!(limited(&why), "after a swap of the pool: {why}");
    both(&with_sysvar, gives_a).unwrap_or_else(|why| panic!("before a swap of the pool: {why}"));
    assert_eq!(
        typed(&after).fee_numerator(&pair.quote.mint, &after.clock()),
        Ok(flat)
    );
    assert_eq!(each_way(name, &case, &after), 2);
    // A limiter with nothing set limits nothing, inside its window too:
    // the base fee both ways, to the atom.
    let mut unset = inside.clone();
    write(&mut unset, &key, 22, &[0; 2]);
    write(&mut unset, &key, 24, &[0; 16]);
    assert_eq!(
        typed(&unset).fee_numerator(&pair.quote.mint, &unset.clock()),
        Ok(flat)
    );
    assert_eq!(each_way(name, &case, &unset), 2);
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone: another venue's pools start
/// with the same eight bytes, under another program.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_pumpfun::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_clmm::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("meteora-damm-v2-only-b").remove(0);
    let key = pool_of(&case);
    let account = &case.accounts[&key];
    let roles: Vec<(Address, Role)> = registry
        .roles(&account.owner, &account.data)
        .map(|(venue, role)| (venue.info().program, role))
        .collect();
    assert_eq!(roles, [(program::PROGRAM, Role::Pool)]);
    assert_eq!(
        dad_venue_pumpswap::program::account::POOL,
        program::account::POOL
    );
    assert!(std::ptr::eq(
        registry.by_program(&program::PROGRAM).unwrap().info(),
        MODULE.info()
    ));
}

/// **The pool a launch curve migrates into is found from its coin alone**,
/// as the coin's successor (`Venue::successors`; the module derives no
/// pool of a coin). The configs this module derives with are the ones
/// Meteora DBC's module migrates under, one a fee option. Each curve
/// recorded among that venue's cases that migrates into this program
/// names its successor (`DbcPool::successor`), the pool of its two mints
/// under the config of its fee option, whether it migrated or not. Where
/// the curve is quoted in wrapped SOL or USDC this module derives that
/// address from the coin alone; where it migrated, it opens the pool
/// found from the coin, from the accounts the case recorded, and not
/// found from a mint that is not the pool's. A curve quoted in another
/// token migrates into the pool of the coin and that token, which the
/// coin alone does not give: it is found by its account, as before. And
/// of this module's own recorded pools, those at a migration's address
/// with a side in wrapped SOL or USDC are successors of their other mint,
/// and no other pool of either.
#[test]
fn the_pool_a_migration_makes_is_its_coins_successor() {
    use dad_venue_meteora_dbc::{program::migration, DbcPool};
    assert_eq!(program::MIGRATION_CONFIGS, migration::DAMM_V2_CONFIGS);
    let curves = dad_venue_meteora_dbc::MODULE.info();
    let (mut derived, mut opened, mut other) = (0, 0, 0);
    let (mut quotes, mut options) = (std::collections::BTreeSet::new(), Vec::new());
    for (name, case, fresh) in proof::each_recorded("meteora-dbc-") {
        let curve = case
            .accounts
            .iter()
            .find(|(_, a)| curves.role(&a.owner, &a.data) == Some(Role::Pool))
            .map(|(key, _)| *key)
            .unwrap_or_else(|| panic!("{name}: no curve"));
        let own = DbcPool::at(curve, &fresh.chain()).unwrap();
        let (owner, successor) = own.successor().unwrap();
        if owner != program::PROGRAM {
            continue;
        }
        let (coin, quote_mint) = (own.pair().base.mint, own.pair().quote.mint);
        let option = own.config().migration_fee_option;
        let config = program::MIGRATION_CONFIGS[usize::from(option)];
        assert_eq!(
            program::config_pool(&config, &coin, &quote_mint),
            Some(successor),
            "{name}: the config of the fee option"
        );
        assert!(MODULE.derive(&coin).is_empty(), "{name}");
        let candidates = MODULE.successors(&coin);
        assert_eq!(candidates.len(), 14, "{name}");
        assert!(candidates.iter().all(|c| c.mint == Some(coin)), "{name}");
        let found = candidates.iter().find(|c| c.pool == successor);
        if !program::DERIVED_QUOTES.contains(&quote_mint) {
            assert_eq!(found, None, "{name}");
            other += 1;
            continue;
        }
        let found = found.unwrap_or_else(|| panic!("{name}: {successor} is not derived"));
        quotes.insert(quote_mint);
        derived += 1;
        if !case.accounts.contains_key(&successor) {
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
        options.push(option);
        opened += 1;
    }
    // Both quotes are the curves' own.
    assert_eq!(quotes.len(), program::DERIVED_QUOTES.len());
    options.sort_unstable();
    assert_eq!(
        (derived, opened, other, options),
        (14, 2, 3, vec![4, 6]),
        "curves whose pool is their coin's successor, of them migrated and opened, curves \
         quoted in another token, the fee options of the migrations opened"
    );
    let (mut mine, mut not) = (0, 0);
    for (name, case, fresh) in proof::each_recorded(CASES) {
        let key = pool_of(&case);
        let pair = open(&fresh, &case).pair();
        let mints = [pair.base.mint, pair.quote.mint];
        let made = program::MIGRATION_CONFIGS
            .iter()
            .any(|config| program::config_pool(config, &mints[0], &mints[1]) == Some(key));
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
                    .any(|q| q != mint && mints.contains(q))
            })
            .collect();
        if made && !quoted.is_empty() {
            assert_eq!(from, quoted, "{name}");
            let found = Candidate::of_mint(key, from[0]);
            assert_eq!(MODULE.open(&found, &fresh.chain()).unwrap().key(), key);
            mine += 1;
        } else {
            assert_eq!(from, [], "{name}");
            not += 1;
        }
    }
    assert_eq!(
        (mine, not),
        (2, 14),
        "recorded pools that are their coin's successors, pools found by their account"
    );
}

/// **A mint that withholds a fee on every transfer is priced on what
/// arrives.** The pool prices what reaches its vault, and the trader
/// receives what the mint leaves of what the vault sent: each way, with
/// the input pinned and with the output pinned, to the atom.
#[test]
fn a_mint_that_withholds_a_fee_is_priced_on_what_arrives() {
    let mut ran_all = 0;
    for name in [
        "meteora-damm-v2-transfer-fee",
        "meteora-damm-v2-rate-limiter",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        // Token a is the mint that withholds, and a quote reads it; the
        // pool lists both mints, which a leg's number is read off.
        let mint = fresh.account(&pair.base.mint).unwrap();
        let fee = dad_token::mint::transfer_fee_config(&mint.data)
            .unwrap()
            .expect("a mint with a transfer fee");
        assert!(fee.charges(None), "{name}");
        assert_eq!(
            pool.reads(&pair.base.mint, Walk::WIDEST, &fresh.chain()),
            [pair.base.mint, pair.quote.mint],
            "{name}"
        );
        // A sale of the token: the vault receives less than the trader
        // sent.
        let amount = on_chain.token_a_amount / 50;
        let mut bench = fresh.clone();
        let before = balance(&bench, &on_chain.token_a_vault);
        let done = held(
            name,
            &case,
            &mut bench,
            &pair.base.mint,
            amount,
            Mode::ExactIn,
        );
        let arrived = balance(&bench, &on_chain.token_a_vault) - before;
        assert!(arrived < done.paid, "{name}: {arrived} of {}", done.paid);
        // A buy of it: the trader receives less than the vault sent.
        let amount = on_chain.token_b_amount / 50;
        let mut bench = fresh.clone();
        let before = balance(&bench, &on_chain.token_a_vault);
        let done = held(
            name,
            &case,
            &mut bench,
            &pair.quote.mint,
            amount,
            Mode::ExactIn,
        );
        let sent = before - balance(&bench, &on_chain.token_a_vault);
        assert!(done.received < sent, "{name}: {} of {sent}", done.received);
        // With the output pinned: the trader receives the amount asked,
        // and sends the amount quoted.
        for (input, want) in [
            (pair.quote.mint, on_chain.token_a_amount / 100),
            (pair.base.mint, on_chain.token_b_amount / 100),
        ] {
            let mut bench = fresh.clone();
            held(name, &case, &mut bench, &input, want, Mode::ExactOut);
            ran_all += 1;
        }
        ran_all += 2;
    }
    assert_eq!(ran_all, 8);
}

/// **A pool from before the tracked amounts is priced as the program
/// rewrites it.** No such pool is left on chain: one is written, with its
/// layout marked as the first and its tracked amounts cleared. The program
/// writes them from the pool's position before it swaps, and the module
/// prices on the same: the swap pays the quote to the atom, each way and
/// in each mode, and the account the swap leaves is of the layout of
/// today.
#[test]
fn a_pool_of_the_first_layout_is_priced_as_the_program_rewrites_it() {
    let mut ran_all = 0;
    for name in ["meteora-damm-v2-only-b", "meteora-damm-v2-both-token"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let mut first = fresh.clone();
        write(&mut first, &key, 696, &[0]);
        write(&mut first, &key, 680, &[0; 16]);
        let typed = DammV2Pool::at(key, &first.chain()).unwrap();
        let tracked = typed.tracked_reserves().unwrap();
        assert!(tracked.a > 0 && tracked.b > 0, "{name}: {tracked:?}");
        let pool = open(&first, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let Some((amount, pays)) = priced(&first, &*pool, &input) else {
                    panic!("{name}: no swap of {input} has a price");
                };
                let amount = match mode {
                    Mode::ExactIn => amount,
                    Mode::ExactOut => pays,
                };
                let what = format!("{name}: {amount} of {input}, {mode:?}, the first layout");
                let quoted = quote(&first, &*pool, &input, amount, mode, Walk::WIDEST)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let (amount_in, amount_out) = match mode {
                    Mode::ExactIn => (amount, quoted.amount),
                    Mode::ExactOut => (quoted.amount, amount),
                };
                let mut bench = first.clone();
                let req = request(&bench, &*pool, &input, amount_in, amount_out, mode);
                one_atom_short(&bench, &*pool, &req, EXCEEDED_SLIPPAGE)
                    .unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
                let ran = swap(&mut bench, &*pool, &req)
                    .unwrap()
                    .ran()
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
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
                // The program wrote the amounts it tracks, and they are
                // the module's moved by the swap, to the atom: what came
                // in less the fee taken from it, what went out and the
                // fee taken from that.
                let after = state(&bench, &key);
                assert_eq!(after.layout_version, 1, "{what}");
                let (tracked_in, tracked_out, after_in, after_out) = if input == pair.base.mint {
                    (
                        tracked.a,
                        tracked.b,
                        after.token_a_amount,
                        after.token_b_amount,
                    )
                } else {
                    (
                        tracked.b,
                        tracked.a,
                        after.token_b_amount,
                        after.token_a_amount,
                    )
                };
                let (fee_in, fee_out) = if quoted.fee_mint == input {
                    (quoted.fee_amount, 0)
                } else {
                    (0, quoted.fee_amount)
                };
                assert_eq!(
                    (after_in, after_out),
                    (
                        tracked_in + amount_in - fee_in,
                        tracked_out - amount_out - fee_out
                    ),
                    "{what}: what the program tracks after the swap"
                );
                println!(
                    "{name}: the first layout tracks {} and {}",
                    tracked.a, tracked.b
                );
                ran_all += 1;
            }
        }
    }
    assert_eq!(ran_all, 8);
}

/// The amounts a pool is asked for past the ladder, each way: fifty
/// thousand SOL, or fifty trillion atoms of a coin.
const FAR: [u64; 1] = [50_000_000_000_000];

/// **What a swap burns, by the number its leg declares**: on every
/// recorded pool as it is and written back to the first layout, each way,
/// at every size of the ladder and far past it.
///
/// A leg declares the program's own number by what its pool is, with a
/// dynamic fee or not, compounding or not, and more on the first layout,
/// which the program rewrites before it swaps; and each transfer and the
/// program's look through each mint, by the mints. What the program burns
/// moves with the size too: its arithmetic is longer on larger numbers.
/// Every swap is held to all a swap is held to and to its leg's number,
/// which it does not pass; by layout and by what the pool is, the least
/// and the most a swap came under its number are pinned, with the closest
/// a swap came to its number on the ladder and past it. The comment of
/// the module's numbers and the page of this folder take theirs from
/// here.
#[test]
fn a_swap_burns_within_its_legs_number_at_every_size_and_layout() {
    use std::collections::BTreeMap;
    // By layout and by what the pool is, a dynamic fee and compounding:
    // the swaps, the least and the most one came under its number.
    let mut by_kind: BTreeMap<(&'static str, bool, bool), (u32, u64, u64)> = BTreeMap::new();
    // The closest a swap came to its number on the ladder and past it,
    // in thousandths: with the case, the mode, the size of the swap with
    // its input pinned, the burn and the number.
    type Closest = (u64, String, Mode, u64, u64, u32);
    let mut closest: BTreeMap<(&'static str, bool), Closest> = BTreeMap::new();
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let mut first = fresh.clone();
        write(&mut first, &key, 696, &[0]);
        write(&mut first, &key, TRACKED_A_AT, &[0; 16]);
        let on_chain = state(&fresh, &key);
        let kind = (
            on_chain.dynamic_fee.is_some(),
            CollectFeeMode::of(on_chain.collect_fee_mode) == Some(CollectFeeMode::Compounding),
        );
        for (layout, before) in [("as recorded", &fresh), ("the first layout", &first)] {
            let pool = open(before, &case);
            let pair = pool.pair();
            for input in [pair.quote.mint, pair.base.mint] {
                for (far, amount) in LADDER
                    .into_iter()
                    .map(|amount| (false, amount))
                    .chain(FAR.into_iter().map(|amount| (true, amount)))
                {
                    // With the input pinned, and with the output pinned
                    // at what that swap pays.
                    let Ok(pays) =
                        quote(before, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    else {
                        continue;
                    };
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let what = format!("{name}, {layout}: {amount} of {input}, {mode:?}");
                        let asked = match mode {
                            Mode::ExactIn => amount,
                            Mode::ExactOut => pays.amount,
                        };
                        let Ok(quoted) = quote(before, &*pool, &input, asked, mode, Walk::WIDEST)
                        else {
                            continue;
                        };
                        let amounts = match mode {
                            Mode::ExactIn => (asked, quoted.amount),
                            Mode::ExactOut => (quoted.amount, asked),
                        };
                        let mut bench = (*before).clone();
                        let req = request(&bench, &*pool, &input, amounts.0, amounts.1, mode);
                        let ran = swap(&mut bench, &*pool, &req)
                            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                            .ran()
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        holds(&bench, &case, &*pool, &req, &ran, amounts)
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                        let (burnt, declared) = (ran.leg_units(), ran.leg.compute_units);
                        let under = u64::from(declared) - burnt;
                        let entry =
                            by_kind
                                .entry((layout, kind.0, kind.1))
                                .or_insert((0, u64::MAX, 0));
                        entry.0 += 1;
                        entry.1 = entry.1.min(under);
                        entry.2 = entry.2.max(under);
                        let permille = burnt * 1_000 / u64::from(declared);
                        let entry = closest.entry((layout, far)).or_insert((
                            0,
                            String::new(),
                            mode,
                            0,
                            0,
                            0,
                        ));
                        if permille > entry.0 {
                            *entry = (permille, name.clone(), mode, amount, burnt, declared);
                        }
                    }
                }
            }
        }
    }
    for (kind, under) in &by_kind {
        println!("{kind:?}: {under:?}");
    }
    for (which, closest) in &closest {
        println!("{which:?}: {closest:?}");
    }
    let by_kind: Vec<_> = by_kind
        .into_iter()
        .map(|((layout, dynamic, compounding), (swaps, least, most))| {
            (layout, dynamic, compounding, swaps, least, most)
        })
        .collect();
    assert_eq!(
        by_kind,
        [
            ("as recorded", false, false, 150, 1_621, 3_345),
            ("as recorded", false, true, 54, 5_726, 10_708),
            ("as recorded", true, false, 174, 1_313, 6_862),
            ("as recorded", true, true, 28, 4_073, 7_988),
            ("the first layout", false, false, 150, 1_812, 3_497),
            ("the first layout", true, false, 174, 1_468, 7_004),
        ],
        "by layout, a dynamic fee and compounding: the swaps, the least and the most one came \
         under its number"
    );
    let closest: Vec<_> = closest
        .into_iter()
        .map(
            |((layout, far), (permille, name, mode, amount, burnt, declared))| {
                (layout, far, permille, name, mode, amount, burnt, declared)
            },
        )
        .collect();
    let name = |case: &str| format!("meteora-damm-v2-{case}");
    assert_eq!(
        closest,
        [
            (
                "as recorded",
                false,
                923,
                name("schedule-exponential-time"),
                Mode::ExactOut,
                50_000_000_000,
                19_814,
                21_458
            ),
            (
                "as recorded",
                true,
                938,
                name("schedule-exponential-slot"),
                Mode::ExactOut,
                50_000_000_000_000,
                20_145,
                21_458
            ),
            (
                "the first layout",
                false,
                930,
                name("schedule-exponential-slot"),
                Mode::ExactOut,
                500_000_000_000,
                24_082,
                25_891
            ),
            (
                "the first layout",
                true,
                943,
                name("schedule-exponential-slot"),
                Mode::ExactOut,
                50_000_000_000_000,
                24_423,
                25_891
            ),
        ],
        "by layout, on the ladder and past it: the closest a swap came to its number"
    );
}

/// **A minimum of zero is the request's, and the program takes it.** A
/// leg built for a request that asks nothing writes zero, and the program
/// runs it and pays the quote. It runs also a swap too small to pay an
/// atom, which has no quote: it takes the input and pays nothing. The
/// same swap asked one atom is refused.
#[test]
fn a_minimum_of_zero_is_the_requests_and_the_program_takes_it() {
    let (mut paid, mut paid_nothing, mut refused) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let side = pair.side(&input).unwrap();
            // The leg of a request that asks nothing, sent as built, and
            // held to what every swap is held to, for what it pays.
            let asking_nothing = |amount: u64, pays: u64| {
                let req = request(&fresh, &*pool, &input, amount, 0, Mode::ExactIn);
                assert_eq!(req.min_out(), 0);
                let leg = pool
                    .leg(&req, &fresh.chain(), &fresh.clock())
                    .unwrap_or_else(|decline| panic!("{name}: {amount} of {input}: {decline}"));
                assert_eq!(leg.swap.data[16..24], [0; 8], "{name}: {input}");
                let mut bench = fresh.clone();
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, amount)
                    .unwrap();
                let creations = creations(&bench, &leg);
                let outcome = bench
                    .run(&leg)
                    .unwrap_or_else(|why| panic!("{name}: {amount} of {input}: {why}"));
                let paid = (
                    -outcome.token_delta(&leg.source),
                    outcome.token_delta(&leg.destination),
                );
                let ran = Ran {
                    leg,
                    outcome,
                    creations,
                };
                holds(&bench, &case, &*pool, &req, &ran, (amount, pays))
                    .unwrap_or_else(|why| panic!("{name}: {amount} of {input}: {why}"));
                paid
            };
            for amount in LADDER {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        // At the quote, one atom more is refused.
                        let at_quote =
                            request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
                        one_atom_short(&fresh, &*pool, &at_quote, EXCEEDED_SLIPPAGE)
                            .unwrap_or_else(|why| {
                                panic!("{name}: {amount} of {input}: an atom short: {why}")
                            });
                        assert_eq!(
                            asking_nothing(amount, quoted.amount),
                            (i128::from(amount), i128::from(quoted.amount)),
                            "{name}: {amount} of {input}"
                        );
                        paid += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        assert_eq!(
                            asking_nothing(amount, 0),
                            (i128::from(amount), 0),
                            "{name}: {amount} of {input}: taken and paid"
                        );
                        paid_nothing += 1;
                        // Asked one atom, it is refused, for that.
                        let why = refused_by_both(&case, &fresh, &input, amount).unwrap();
                        assert!(
                            is_the_venues(&why, &program::PROGRAM, EXCEEDED_SLIPPAGE),
                            "{name}: {amount} of {input}: {why}"
                        );
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
    }
    assert_eq!(
        (paid, paid_nothing, refused),
        (171, 21, 21),
        "swaps asked nothing that paid the quote, that paid nothing, and refused asked an atom"
    );
}

/// **A mint its issuer has paused stops the pool, for the module and for
/// the program.** The Token-2022 mint of two recorded pools is written as
/// one that can be paused. Not paused, the swaps pay the quote to the
/// atom; paused, there is no quote either way, and the program refuses
/// the leg a pool opened before the pause still builds.
#[test]
fn a_paused_mint_is_refused_by_both() {
    let (mut ran_all, mut refused) = (0, 0);
    for name in ["meteora-damm-v2-fee-99", "meteora-damm-v2-transfer-fee"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let pair = open(&fresh, &case).pair();
        let mint = pair.base.mint;
        assert_eq!(
            pair.base.token_program,
            dad_token::address::TOKEN_2022_PROGRAM,
            "{name}"
        );
        // The mint with one more extension after the ones it has:
        // `Pausable`, an authority and the flag.
        let pausable = |paused: bool| {
            let mut bench = fresh.clone();
            let mut account = bench.account(&mint).unwrap();
            let data = &mut account.data;
            if data.len() < 166 {
                data.resize(165, 0);
                data.push(1);
            }
            let mut at = 166;
            while at + 4 <= data.len() {
                if u16::from_le_bytes([data[at], data[at + 1]]) == 0 {
                    break;
                }
                at += 4 + usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
            }
            data.truncate(at);
            data.extend_from_slice(&26u16.to_le_bytes());
            data.extend_from_slice(&33u16.to_le_bytes());
            data.extend_from_slice(&[7; 32]);
            data.push(u8::from(paused));
            account.lamports = account.lamports.max(10_000_000);
            bench.svm.set_account(mint, account).unwrap();
            bench
        };
        let quiet = pausable(false);
        let paused = pausable(true);
        assert_eq!(each_way(name, &case, &quiet), 2, "{name}");
        ran_all += 2;
        let pool = open(&quiet, &case);
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {mint} paused: {input}");
            let (amount, _) = priced(&quiet, &*pool, &input).unwrap();
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    quote(&paused, &*pool, &input, amount, mode, Walk::WIDEST),
                    Err(Refusal::Inactive("a mint of the pool is paused")),
                    "{what}"
                );
            }
            let mut bench = paused.clone();
            let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
            let sent = swap(&mut bench, &*pool, &req).unwrap();
            let why = sent
                .outcome
                .err()
                .unwrap_or_else(|| panic!("{what}: the program ran it"));
            assert!(
                is_the_venues(&why, &TOKEN_2022_PROGRAM, MINT_PAUSED),
                "{what}: {why}"
            );
            println!("{what}: refused by both ({why})");
            refused += 1;
        }
    }
    assert_eq!((ran_all, refused), (4, 4));
}

/// **A swap sent alone is run with the flags its leg gives.** With the
/// wallet's token accounts there before it and nothing beside the leg, an
/// account is writable only where the swap's own instruction says so:
/// each way and in each mode the program runs it and pays the quote to the
/// atom. And the leg names writable nothing the swap does not write: with
/// any one of those accounts named read-only, the swap is refused.
#[test]
fn a_swap_sent_alone_is_run_with_the_flags_its_leg_gives() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let Some((amount, pays)) = priced(&fresh, &*pool, &input) else {
                panic!("{name}: no swap of {input} has a price");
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
                assert!(ran.creations.is_empty(), "{what}");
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
                // The pool, the wallet's two token accounts and the two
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
                    let again = swap_alone(&mut bench, &*pool, &req)
                        .unwrap()
                        .ran()
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    holds(&bench, &case, &*pool, &req, &again, (amount_in, amount_out))
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    // The same leg again, on the bench as it was before
                    // the swap, with one account named read-only.
                    let mut bench = fresh.clone();
                    let side = pair.side(&input).unwrap();
                    let trader = bench.trader;
                    bench
                        .fund(&trader, &input, &side.token_program, amount_in)
                        .unwrap();
                    bench.create_token_accounts(&again.leg).unwrap();
                    let mut leg = again.leg.clone();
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
        (ran_all, refused),
        (64, 160),
        "swaps sent alone, and refused with an account read-only"
    );
}

/// **A pool pays out of what it tracks, to the atom**: on the pools of a
/// range of prices, each way and in each mode, a swap is run, and the
/// pool is written to track of the output exactly what that swap took of
/// it, which is what the trader received and, where the fee is taken
/// from the output, the fee. The swap pays the same quote to the atom.
/// Written to track one atom less, the module has no quote and the
/// program refuses the swap with its own error for it.
#[test]
fn a_pool_pays_out_of_what_it_tracks_to_the_atom() {
    let (mut paid, mut refused, mut fee_out) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        if CollectFeeMode::of(on_chain.collect_fee_mode) == Some(CollectFeeMode::Compounding) {
            // What a compounding pool puts back of its fee hides what the
            // swap took: the tracked amounts of the constant product are
            // held by the proofs of its swaps.
            continue;
        }
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            let a_to_b = input == pair.base.mint;
            let (tracked_in, tracked_out, out_at) = if a_to_b {
                (
                    on_chain.token_a_amount,
                    on_chain.token_b_amount,
                    TRACKED_B_AT,
                )
            } else {
                (
                    on_chain.token_b_amount,
                    on_chain.token_a_amount,
                    TRACKED_A_AT,
                )
            };
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let amount = match mode {
                    Mode::ExactIn => (tracked_in / 50).max(1_000_000),
                    Mode::ExactOut => (tracked_out / 50).max(1_000),
                };
                let what = format!("{name}: {amount} of {input}, {mode:?}");
                let Ok(quoted) = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST) else {
                    continue;
                };
                // What the swap takes of what the pool tracks of the
                // output.
                let mut bench = fresh.clone();
                held(&name, &case, &mut bench, &input, amount, mode);
                let left = if a_to_b {
                    state(&bench, &key).token_b_amount
                } else {
                    state(&bench, &key).token_a_amount
                };
                let took = tracked_out - left;
                fee_out += u32::from(quoted.fee_mint != input);
                let mut exactly = fresh.clone();
                write(&mut exactly, &key, out_at, &took.to_le_bytes());
                assert_eq!(
                    quote(
                        &exactly,
                        &*open(&exactly, &case),
                        &input,
                        amount,
                        mode,
                        Walk::WIDEST
                    ),
                    Ok(quoted),
                    "{what}: tracking {took}"
                );
                let mut bench = exactly.clone();
                held(&name, &case, &mut bench, &input, amount, mode);
                paid += 1;
                let mut short = fresh.clone();
                write(&mut short, &key, out_at, &(took - 1).to_le_bytes());
                let short_pool = open(&short, &case);
                assert_eq!(
                    quote(&short, &*short_pool, &input, amount, mode, Walk::WIDEST),
                    Err(Refusal::NoDepth),
                    "{what}: tracking {}",
                    took - 1
                );
                // The leg as it is built where the pool tracks enough,
                // sent where it does not.
                let (amount_in, amount_out) = match mode {
                    Mode::ExactIn => (amount, quoted.amount),
                    Mode::ExactOut => (quoted.amount, amount),
                };
                let req = request(&fresh, &*pool, &input, amount_in, amount_out, mode);
                let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
                let mut bench = short.clone();
                let side = pair.side(&input).unwrap();
                let trader = bench.trader;
                bench
                    .fund(&trader, &input, &side.token_program, amount_in)
                    .unwrap();
                let why = bench
                    .run(&leg)
                    .err()
                    .unwrap_or_else(|| panic!("{what}: the program ran it"));
                assert!(
                    is_the_venues(&why, &program::PROGRAM, MATH_OVERFLOW),
                    "{what}: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(
        (paid, refused, fee_out),
        (51, 51, 29),
        "paid out of exactly what is tracked, refused an atom short, of them with the fee on the output"
    );
}

/// **An exponential schedule is the program's power of its reduction, to
/// the atom of the fee.** A schedule is written on the recorded pool whose
/// fee steps down in seconds: a cliff of 564,144,099 over 10⁹, 1% off a
/// period, three hundred periods of a second, started three hundred
/// seconds before the clock; the pool's dynamic fee, its accumulator at
/// nothing, adds nothing. The program's power multiplies by squaring;
/// by repeated multiplication the fee comes out one unit of 10⁹ lower,
/// 27,666,130 against 27,666,131. At the largest sizes the pool prices,
/// that unit is atoms of the fee: the swaps each way pay the module's
/// quote to the atom.
#[test]
fn an_exponential_schedule_is_the_programs_power_to_the_atom() {
    let name = "meteora-damm-v2-schedule-exponential-time";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    assert_eq!(on_chain.activation_type, 1, "{name}: counted in seconds");
    let now = fresh.clock().unix_timestamp as u64;
    let mut written = fresh.clone();
    write(&mut written, &key, 8, &564_144_099u64.to_le_bytes());
    write(&mut written, &key, 22, &300u16.to_le_bytes());
    write(&mut written, &key, 24, &1u64.to_le_bytes());
    write(&mut written, &key, 32, &100u64.to_le_bytes());
    write(&mut written, &key, 472, &(now - 300).to_le_bytes());
    let pair = open(&written, &case).pair();
    let typed = DammV2Pool::at(key, &written.chain()).unwrap();
    assert_eq!(
        typed.fee_numerator(&pair.quote.mint, &written.clock()),
        Ok(Some(27_666_131)),
        "{name}"
    );
    assert_eq!(each_way(name, &case, &written), 2, "{name}");
}

/// **A transfer fee is the one of the clock's epoch.** The recorded mint
/// that withholds a fee is written with two fees, the older of 1% until
/// an epoch and the newer of 7% from it, at the edges of the clock's
/// epoch: from the next epoch, from this one, from the last one. Each way
/// and in each mode, the swaps pay the module's quote to the atom: the
/// pool prices what reaches its vault and the trader receives what the
/// mint leaves, at the fee of this epoch, and no other.
#[test]
fn a_transfer_fee_is_the_one_of_the_clocks_epoch() {
    let name = "meteora-damm-v2-transfer-fee";
    let (_, case, fresh) = recorded(name).remove(0);
    let pool = open(&fresh, &case);
    let pair = pool.pair();
    let mint = pair.base.mint;
    let epoch = fresh.clock().epoch;
    assert!(epoch > 0, "{name}");
    let data = fresh.account(&mint).unwrap().data;
    // Where the transfer fee's value starts: after its type and length.
    let mut at = 166;
    while u16::from_le_bytes([data[at], data[at + 1]]) != 1 {
        at += 4 + usize::from(u16::from_le_bytes([data[at + 2], data[at + 3]]));
    }
    let at = at + 4;
    let (mut ran_all, mut fees) = (0, Vec::new());
    for from in [epoch + 1, epoch, epoch - 1] {
        let mut bench = fresh.clone();
        let mut account = bench.account(&mint).unwrap();
        // Two authorities and what is withheld, then the older fee and the
        // newer: the epoch it starts at, its ceiling, its rate.
        for (off, (starts, bps)) in [(72, (0u64, 100u16)), (90, (from, 700u16))] {
            let d = &mut account.data[at + off..at + off + 18];
            d[..8].copy_from_slice(&starts.to_le_bytes());
            d[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
            d[16..].copy_from_slice(&bps.to_le_bytes());
        }
        bench.svm.set_account(mint, account).unwrap();
        let written = open(&bench, &case);
        for input in [pair.quote.mint, pair.base.mint] {
            let (amount, _) = priced(&bench, &*written, &input).unwrap();
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let amount = match mode {
                    Mode::ExactIn => amount,
                    Mode::ExactOut => {
                        quote(
                            &bench,
                            &*written,
                            &input,
                            amount,
                            Mode::ExactIn,
                            Walk::WIDEST,
                        )
                        .unwrap()
                        .amount
                    }
                };
                if input == pair.base.mint && mode == Mode::ExactIn {
                    fees.push(
                        quote(&bench, &*written, &input, amount, mode, Walk::WIDEST)
                            .unwrap()
                            .amount,
                    );
                }
                let mut run = bench.clone();
                held(name, &case, &mut run, &input, amount, mode);
                ran_all += 1;
            }
        }
    }
    // The fee of the next epoch is not this one's: the first stop quotes
    // another number than the two after it.
    assert!(fees[0] != fees[1] && fees[1] == fees[2], "{name}: {fees:?}");
    assert_eq!(ran_all, 12, "{name}");
}

/// **A mint that does not transfer stops the pool, for the module and for
/// the program.** Token a of a recorded pool, a Token-2022 mint, is
/// written with the extension that makes its tokens not transferable and
/// nothing else: there is no quote either way, and the program refuses
/// the swap with the Token-2022 program's own error for it
/// (`NonTransferable`). The pool's vault of the mint is given the
/// extension every account of such a mint has.
#[test]
fn a_mint_that_does_not_transfer_is_refused_by_both() {
    let mut refused = 0;
    for name in [
        "meteora-damm-v2-fee-99",
        "meteora-damm-v2-price-schedule-both-token",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let mint = pair.base.mint;
        assert_eq!(pair.base.token_program, TOKEN_2022_PROGRAM, "{name}");
        // `NonTransferable` on the mint, and `NonTransferableAccount` on
        // each of its token accounts the case holds, as the Token-2022
        // program gives one to every account of such a mint.
        let mut stuck = fresh.clone();
        add_extension(&mut stuck, &mint, 9, &[]);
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
        assert!(!accounts.is_empty(), "{name}: the vault of the mint");
        for key in accounts {
            add_extension(&mut stuck, &key, 13, &[]);
        }
        let stuck_pool = open(&stuck, &case);
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {mint} does not transfer: {input}");
            let (amount, _) = priced(&fresh, &*pool, &input).unwrap();
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    quote(&stuck, &*stuck_pool, &input, amount, mode, Walk::WIDEST),
                    Err(Refusal::Unsupported(
                        "a mint of the pool calls a program on transfer, or does not transfer"
                    )),
                    "{what}"
                );
            }
            let req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
            let mut bench = stuck.clone();
            let side = pair.side(&input).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &side.token_program, amount)
                .unwrap();
            let why = bench
                .run(&leg)
                .err()
                .unwrap_or_else(|| panic!("{what}: the program ran it"));
            assert!(
                is_the_venues(&why, &TOKEN_2022_PROGRAM, NON_TRANSFERABLE),
                "{what}: {why}"
            );
            println!("{what}: refused by both ({why})");
            refused += 1;
        }
    }
    assert_eq!(refused, 4);
}

/// **What the program did with a swap the module has no quote for**, sent
/// all the same with the loosest limit there is: a minimum of zero, or,
/// with the output pinned, a ceiling of a quarter of the most a balance
/// can be, which the trader holds.
enum Unquoted {
    /// Refused, with the program's own error for a sum, a difference or a
    /// division out of range (`MathOverflow`).
    Refused,
    /// Run with the input pinned: it took the input and paid nothing.
    PaidNothing,
    /// Run with the output pinned: it paid the output and took nothing.
    TookNothing,
}

fn unquoted(
    what: &str,
    case: &Case,
    fresh: &Bench,
    bench: &Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Unquoted {
    // The leg of the pool as it was recorded: the leg of a swap with no
    // quote is the same instruction.
    let pool = open(fresh, case);
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, 0),
        Mode::ExactOut => (u64::MAX / 4, amount),
    };
    let req = request(bench, &*pool, input, amount_in, amount_out, mode);
    let mut bench = bench.clone();
    let sent = swap(&mut bench, &*pool, &req).unwrap_or_else(|decline| panic!("{what}: {decline}"));
    match sent.outcome {
        Err(why) => {
            assert!(
                is_the_venues(&why, &program::PROGRAM, MATH_OVERFLOW),
                "{what}: {why}"
            );
            Unquoted::Refused
        }
        Ok(outcome) => {
            let took = -outcome.token_delta(&sent.leg.source);
            let paid = outcome.token_delta(&sent.leg.destination);
            match mode {
                Mode::ExactIn => {
                    assert_eq!(
                        (took, paid),
                        (i128::from(amount), 0),
                        "{what}: no quote, and the program ran it"
                    );
                    Unquoted::PaidNothing
                }
                Mode::ExactOut => {
                    assert_eq!(
                        (took, paid),
                        (0, i128::from(amount)),
                        "{what}: no quote, and the program ran it"
                    );
                    Unquoted::TookNothing
                }
            }
        }
    }
}

/// **The price a pool priced on a constant product has on chain is the
/// one the module computes** from what the pool tracks: the square root
/// of b over a, rounded down twice.
fn the_price_is_of_what_the_pool_tracks(what: &str, bench: &Bench, key: &Address) {
    let pool = state(bench, key);
    assert_eq!(
        constant_product_sqrt_price(pool.token_a_amount, pool.token_b_amount),
        Some(pool.sqrt_price),
        "{what}: the price of {} and {}",
        pool.token_a_amount,
        pool.token_b_amount
    );
}

/// **A pool priced on a constant product writes its price after every
/// swap from what it then tracks**, the share of the fee it keeps
/// included: on the three recorded pools, each way over the ladder and
/// with the output pinned, the price in the pool's account after the swap
/// is the one the module computes from the two amounts the account
/// tracks. The recorded accounts hold that price too.
#[test]
fn a_constant_product_writes_the_price_of_what_it_tracks() {
    let mut ran_all = 0;
    for name in [
        "meteora-damm-v2-compounding",
        "meteora-damm-v2-compounding-dynamic",
        "meteora-damm-v2-compounding-price-schedule",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        the_price_is_of_what_the_pool_tracks(name, &fresh, &key);
        let pair = open(&fresh, &case).pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let pool = open(&fresh, &case);
                let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                for (asked, mode) in [(amount, Mode::ExactIn), (quoted.amount, Mode::ExactOut)] {
                    let what = format!("{name}: {asked} of {input}, {mode:?}");
                    let mut bench = fresh.clone();
                    let before = state(&bench, &key).sqrt_price;
                    held(name, &case, &mut bench, &input, asked, mode);
                    the_price_is_of_what_the_pool_tracks(&what, &bench, &key);
                    assert_ne!(state(&bench, &key).sqrt_price, before, "{what}");
                    ran_all += 1;
                }
            }
        }
    }
    assert_eq!(ran_all, 70, "swaps on pools priced on a constant product");
}

/// **A pool priced on a constant product, at the edge of tracking
/// nothing.** Written: the recorded compounding pool, and the one with a
/// dynamic fee, made to track nothing, one atom or two of either token,
/// and of both. No swap leaves a pool so.
///
/// The program writes such a pool's price after every swap from what it
/// then tracks, b over a. A swap that would leave it nothing of token a
/// divides by nothing, and the program refuses it (`MathOverflow`): that
/// is a swap that gives token b to a pool that tracks none of it, which
/// the constant product would pay all it tracks of token a. The module
/// has no quote for it. The other way round the program runs: a swap that
/// gives token a to a pool that tracks none of it is paid all the pool
/// tracks of token b, less the fee, and that is what the module quotes.
///
/// Every swap of the table is held one way or the other. Where the module
/// quotes, the program pays the quote to the atom, its limit is the
/// request's, and the price it writes is the module's. Where the module
/// has no quote, the program refuses the swap with that error, or runs a
/// swap that moves nothing one way: with the input pinned it takes the
/// input and pays nothing, a swap too small to pay an atom; with the
/// output pinned, on a pool that tracks nothing of token b and has no
/// dynamic fee, it pays the output of token a and takes nothing, which
/// the module does not quote.
#[test]
fn a_constant_product_is_left_some_of_token_a_or_has_no_quote() {
    let (mut paid, mut refused, mut paid_nothing, mut took_nothing) = (0, 0, 0, 0);
    let (mut all_of_a, mut all_of_b) = (0, 0);
    for name in [
        "meteora-damm-v2-compounding",
        "meteora-damm-v2-compounding-dynamic",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let (a, b) = (on_chain.token_a_amount, on_chain.token_b_amount);
        let dynamic = on_chain.dynamic_fee.is_some();
        let pair = open(&fresh, &case).pair();
        for (tracked_a, tracked_b) in [
            (0, b),
            (1, b),
            (2, b),
            (a, 0),
            (a, 1),
            (a, 2),
            (0, 0),
            (1, 1),
            (0, 1),
            (1, 0),
        ] {
            let mut written = fresh.clone();
            write(&mut written, &key, TRACKED_A_AT, &tracked_a.to_le_bytes());
            write(&mut written, &key, TRACKED_B_AT, &tracked_b.to_le_bytes());
            for (input, gives_a) in [(pair.base.mint, true), (pair.quote.mint, false)] {
                let (tracked_in, tracked_out) = if gives_a {
                    (tracked_a, tracked_b)
                } else {
                    (tracked_b, tracked_a)
                };
                let mut asked = vec![
                    (1, Mode::ExactIn),
                    (2, Mode::ExactIn),
                    (1_000, Mode::ExactIn),
                    (1_000_000_000, Mode::ExactIn),
                    (1, Mode::ExactOut),
                ];
                for out in [tracked_out.saturating_sub(1), tracked_out] {
                    if out > 1 {
                        asked.push((out, Mode::ExactOut));
                    }
                }
                for (amount, mode) in asked {
                    let what = format!(
                        "{name}: tracking {tracked_a} and {tracked_b}: {amount} of {input}, {mode:?}"
                    );
                    let pool = open(&written, &case);
                    match quote(&written, &*pool, &input, amount, mode, Walk::WIDEST) {
                        Ok(quoted) => {
                            let mut bench = written.clone();
                            held(name, &case, &mut bench, &input, amount, mode);
                            the_price_is_of_what_the_pool_tracks(&what, &bench, &key);
                            assert_ne!(state(&bench, &key).token_a_amount, 0, "{what}");
                            // All the pool tracks of token b, for any
                            // amount of a token a it tracks none of.
                            if gives_a && tracked_a == 0 {
                                assert_eq!(mode, Mode::ExactIn, "{what}");
                                assert_eq!(
                                    quoted.amount + quoted.fee_amount,
                                    tracked_b,
                                    "{what}: the quote and its fee"
                                );
                                all_of_b += 1;
                            }
                            paid += 1;
                        }
                        Err(Refusal::NoDepth) => {
                            let did =
                                unquoted(&what, &case, &fresh, &written, &input, amount, mode);
                            // What the constant product would pay for
                            // token b a pool tracks none of: all of
                            // token a.
                            let takes_all_of_a = !gives_a
                                && tracked_in == 0
                                && tracked_out > 0
                                && mode == Mode::ExactIn
                                && amount > 1;
                            match did {
                                Unquoted::Refused => {
                                    all_of_a += u32::from(takes_all_of_a);
                                    refused += 1;
                                }
                                Unquoted::PaidNothing => {
                                    assert!(!takes_all_of_a, "{what}");
                                    paid_nothing += 1;
                                }
                                Unquoted::TookNothing => {
                                    assert!(
                                        !gives_a && tracked_in == 0 && !dynamic,
                                        "{what}: the program took nothing"
                                    );
                                    took_nothing += 1;
                                }
                            }
                        }
                        Err(other) => panic!("{what}: {other}"),
                    }
                }
            }
        }
    }
    println!(
        "{paid} paid the quote, {all_of_b} of them all the pool tracks of token b; {refused} \
         refused by both, {all_of_a} of them for all the pool tracks of token a; {paid_nothing} \
         ran and paid nothing, {took_nothing} ran and took nothing"
    );
    assert_eq!(
        (paid, all_of_b, refused, all_of_a),
        (50, 8, 108, 12),
        "paid the quote, all of token b; refused by both, all of token a"
    );
    assert_eq!(
        (paid_nothing, took_nothing),
        (68, 2),
        "no quote, and the program ran a swap that paid nothing, that took nothing"
    );
}

/// **The bins of a dynamic fee are counted on a pool priced on a constant
/// product**, as on any other. Written: the recorded compounding pool
/// with a dynamic fee, its reference, the time of its last update and the
/// price in its account moved.
///
/// After a swap the program counts the bins from the reference to the
/// price the swap leaves, which on such a pool is the price of what it
/// then tracks, and from the price the account had before. It cannot
/// count between two prices one of which is nothing, or 2⁶⁴ times the
/// other or more, and refuses the swap (`MathOverflow`). The reference is
/// the written one inside the filter period, and the account's price from
/// the end of it.
///
/// The recorded price is a little over four in Q64.64. A reference of 5
/// counts for every swap; of 4, only for the one swap of the table that
/// leaves a price under four, the larger one that gives token a: the
/// count is to the price after the swap, not the one before. The same
/// with the account's price written at 5, at 1 and at nothing, beside the
/// reference the pool was recorded at.
///
/// Every swap of the table is held one way or the other: where the module
/// quotes, the program pays the quote to the atom; where it does not, the
/// program refuses with that error.
#[test]
fn the_bins_of_a_dynamic_fee_are_counted_on_a_constant_product() {
    let name = "meteora-damm-v2-compounding-dynamic";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let on_chain = state(&fresh, &key);
    let dynamic = on_chain.dynamic_fee.expect("a dynamic fee");
    let now = fresh.clock().unix_timestamp as u64;
    let filter = u64::from(dynamic.filter_period);
    assert!(
        now - dynamic.last_update_timestamp >= filter,
        "recorded past its filter period"
    );
    let price = on_chain.sqrt_price;
    let whole = price >> 64;
    assert_eq!(whole, 4, "the recorded price, in whole units");
    let pair = open(&fresh, &case).pair();
    // The reference, the seconds since the last update, the price in the
    // account.
    let inside = filter - 1;
    let mut states = Vec::new();
    for reference in [
        0,
        1,
        whole - 1,
        whole,
        whole + 1,
        price,
        price << 62,
        u128::MAX,
    ] {
        for elapsed in [0, inside, filter] {
            states.push((reference, elapsed, price));
        }
    }
    for stored in [0, 1, whole, whole + 1, price * 2] {
        for elapsed in [0, inside, filter] {
            states.push((dynamic.sqrt_price_reference, elapsed, stored));
        }
    }
    let (mut paid, mut refused, mut at_four) = (0, 0, Vec::new());
    for (reference, elapsed, stored) in states {
        let mut written = fresh.clone();
        write(&mut written, &key, REFERENCE_AT, &reference.to_le_bytes());
        write(
            &mut written,
            &key,
            LAST_UPDATE_AT,
            &(now - elapsed).to_le_bytes(),
        );
        write(&mut written, &key, SQRT_PRICE_AT, &stored.to_le_bytes());
        for input in [pair.base.mint, pair.quote.mint] {
            for (amount, mode) in [
                (1_000, Mode::ExactIn),
                (1_000_000_000, Mode::ExactIn),
                (10_000_000, Mode::ExactOut),
            ] {
                let what = format!(
                    "{name}: a reference of {reference}, {elapsed} seconds on, a price of \
                     {stored}: {amount} of {input}, {mode:?}"
                );
                let pool = open(&written, &case);
                let quoted = quote(&written, &*pool, &input, amount, mode, Walk::WIDEST);
                let counted = match quoted {
                    Ok(_) => {
                        let mut bench = written.clone();
                        held(name, &case, &mut bench, &input, amount, mode);
                        the_price_is_of_what_the_pool_tracks(&what, &bench, &key);
                        paid += 1;
                        true
                    }
                    // No bins between the two prices, or nothing to
                    // count from.
                    Err(Refusal::NoDepth | Refusal::Degenerate(_)) => {
                        assert!(
                            matches!(
                                unquoted(&what, &case, &fresh, &written, &input, amount, mode),
                                Unquoted::Refused
                            ),
                            "{what}: the program ran it"
                        );
                        refused += 1;
                        false
                    }
                    Err(other) => panic!("{what}: {other}"),
                };
                // Past the filter period the reference is the account's
                // price, whatever was written.
                if elapsed >= filter && stored == price {
                    assert!(counted, "{what}");
                }
                if reference == whole && elapsed < filter {
                    at_four.push((input == pair.base.mint, amount, mode, counted));
                }
                if (reference == whole + 1 || reference == price) && stored == price {
                    assert!(counted, "{what}");
                }
                if reference < whole && elapsed < filter {
                    assert!(!counted, "{what}");
                }
            }
        }
    }
    // A reference of four, inside the filter period: counted to the
    // price the swap leaves.
    for (gives_a, amount, mode, counted) in at_four {
        let leaves_under_four = gives_a && amount == 1_000_000_000 && mode == Mode::ExactIn;
        assert_eq!(
            counted,
            leaves_under_four,
            "a reference of 4: {amount} of token {}, {mode:?}",
            if gives_a { "a" } else { "b" }
        );
    }
    println!("{paid} paid the quote, {refused} refused by both");
    assert_eq!(
        (paid, refused),
        (137, 97),
        "paid the quote, refused by both"
    );

    // The atom at which the count turns. With four to count from, as the
    // reference or as the account's price, a swap that gives token a is
    // counted from the first amount that leaves a price under four: the
    // module's quotes find that amount, the program pays its quote, and
    // refuses one atom less. The price is the one of what the pool tracks
    // after the swap, the share of the fee it keeps included: without
    // that share the amount is another.
    let mut turns = Vec::new();
    for (reference, stored) in [(whole, price), (dynamic.sqrt_price_reference, whole)] {
        let mut written = fresh.clone();
        write(&mut written, &key, REFERENCE_AT, &reference.to_le_bytes());
        write(&mut written, &key, LAST_UPDATE_AT, &now.to_le_bytes());
        write(&mut written, &key, SQRT_PRICE_AT, &stored.to_le_bytes());
        let pool = open(&written, &case);
        let input = pair.base.mint;
        let quotes = |amount: u64| match quote(
            &written,
            &*pool,
            &input,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        ) {
            Ok(_) => true,
            Err(Refusal::NoDepth) => false,
            Err(other) => panic!("{name}: {amount}: {other}"),
        };
        let (mut none, mut some) = (1_000u64, 1_000_000_000u64);
        assert!(!quotes(none) && quotes(some), "{name}");
        while some - none > 1 {
            let middle = none + (some - none) / 2;
            if quotes(middle) {
                some = middle;
            } else {
                none = middle;
            }
        }
        let what = format!("{name}: a reference of {reference}, a price of {stored}");
        let mut bench = written.clone();
        held(name, &case, &mut bench, &input, some, Mode::ExactIn);
        let left = state(&bench, &key);
        the_price_is_of_what_the_pool_tracks(&what, &bench, &key);
        assert_eq!(left.sqrt_price >> 64, whole - 1, "{what}: {some}");
        assert!(
            matches!(
                unquoted(&what, &case, &fresh, &written, &input, none, Mode::ExactIn),
                Unquoted::Refused
            ),
            "{what}: {none}: the program ran it"
        );
        // One atom less leaves a price of four or more, by the pool's
        // own arithmetic on a pool that counts nothing.
        let mut uncounted = fresh.clone();
        held(name, &case, &mut uncounted, &input, none, Mode::ExactIn);
        assert_eq!(
            state(&uncounted, &key).sqrt_price >> 64,
            whole,
            "{what}: {none}"
        );
        turns.push(some);
    }
    println!("the count turns at {turns:?} atoms of token a");
    assert_eq!(
        turns,
        [426_286_796, 426_286_796],
        "the first amounts that are counted"
    );
}

/// **A swap on a written state, held one way or the other**: where the
/// module quotes, the program pays the quote to the atom, and is held as
/// every swap is ([`held`]); where it has no quote for the pool's depth
/// or for its fee, the program refuses the swap with its own error for a
/// sum, a difference or a division out of range (`MathOverflow`). `true`
/// where it was paid.
fn paid_or_refused_by_both(
    name: &str,
    what: &str,
    case: &Case,
    fresh: &Bench,
    written: &Bench,
    input: &Address,
    (amount, mode): (u64, Mode),
) -> bool {
    let pool = open(written, case);
    match quote(written, &*pool, input, amount, mode, Walk::WIDEST) {
        Ok(_) => {
            held(name, case, &mut written.clone(), input, amount, mode);
            true
        }
        Err(Refusal::NoDepth | Refusal::Degenerate(_)) => {
            assert!(
                matches!(
                    unquoted(what, case, fresh, written, input, amount, mode),
                    Unquoted::Refused
                ),
                "{what}: no quote, and the program ran it"
            );
            false
        }
        Err(other) => panic!("{what}: {other}"),
    }
}

/// **The last of `low..=high` that `quoted` answers, where it answers
/// `low`, does not answer `high`, and never answers again past the first
/// it does not**: the two neighbours a boundary lies between.
fn last_quoted(low: u128, high: u128, quoted: impl Fn(u128) -> bool) -> (u128, u128) {
    assert!(
        quoted(low) && !quoted(high),
        "{low} and {high} are not either side"
    );
    let (mut some, mut none) = (low, high);
    while none - some > 1 {
        let middle = some + (none - some) / 2;
        if quoted(middle) {
            some = middle;
        } else {
            none = middle;
        }
    }
    (some, none)
}

/// **A count of bins is carried as far as the program's arithmetic
/// carries it, and no further.** After a swap on a pool with a dynamic
/// fee the program counts the bins from the reference price to the price
/// the swap leaves, doubles the count, takes it in basis points and adds
/// it to the volatility reference; then counts them from the price
/// before, and doubles that. Each step is held to 128 bits, and the swap
/// fails where one is not (`MathOverflow`). The module follows each.
///
/// Written, on a pool of a range of prices and on one priced on a
/// constant product, inside the filter period: the bin step the bins are
/// counted with, from 1 to the one the program writes
/// (1,844,674,407,370,955, a basis point; no pool has another); the
/// reference price, from 1 to 10¹⁶ times the price; the volatility
/// reference, as recorded and at the most 128 bits hold. Every swap of
/// the table is held one way or the other: where the module quotes, the
/// program pays the quote to the atom; where it does not, the program
/// refuses.
///
/// And each line to the unit, by the module's own quotes:
///
/// - the sum, at the program's own bin step: the largest volatility
///   reference a swap's count can be added to is paid, and one more is
///   refused;
/// - the count in basis points, at a bin step of 1: the furthest
///   reference price above the pool's whose count still fits is paid, and
///   one more is refused;
/// - the sum again, at a bin step of 32,768, with the reference price as
///   far from the pool's as the program still counts from: the largest
///   volatility reference the count can be added to is paid and one more
///   refused, and it is under half of what 128 bits hold. Only from a bin
///   step of 40,000 does every count fit beside a volatility reference
///   under that half: on the pool of a range of prices, whose reference
///   can be all but 2⁶⁴ times its price, the largest one is under the
///   half at a bin step of 39,999 too, and over it at 40,000;
/// - the sum onto what the reduction factor keeps of the accumulator, on
///   the constant product: from the end of the filter period the bins
///   are counted from the price in the account, which there prices
///   nothing; at a bin step of 1 the furthest such price above the
///   pool's own whose count fits is paid and one more refused, between
///   the two periods, where the count is added to what is kept of an
///   accumulator written at 2¹⁰⁰ (with the bin step in basis points at
///   nothing, for the variable fee), and past them, where it is added
///   to nothing: the first is the nearer;
/// - before the swap, what the reduction factor keeps of the
///   accumulator, from the end of the filter period to the decay period:
///   with the largest accumulator there is, the swap is refused between
///   the two and paid either side of them;
/// - the doubling of the count from the price before, on the constant
///   product, where the price in the account prices nothing: with that
///   price written more than 2⁶³ times under the price the swap leaves,
///   a bin step of 1 is refused and a bin step of 2 paid; written at 8,
///   which is that far under the price one swap leaves and not under
///   the other's, a bin step of 1 is paid one way and refused the other.
#[test]
fn a_count_of_bins_past_the_programs_arithmetic_has_no_quote() {
    /// The bin step of a dynamic fee, in Q64.64, and its volatility
    /// reference.
    const BIN_STEP_AT: usize = 88;
    const VOLATILITY_REFERENCE_AT: usize = 136;
    /// Its bin step in basis points, and its accumulator.
    const BIN_STEP_BPS_AT: usize = 72;
    const ACCUMULATOR_AT: usize = 120;
    /// The bin step the program writes: a basis point.
    const BIN_STEP: u128 = 1_844_674_407_370_955;
    let (mut paid, mut refused) = (0, 0);
    let mut lines = Vec::new();
    for name in [
        "meteora-damm-v2-dynamic-fee",
        "meteora-damm-v2-compounding-dynamic",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let dynamic = on_chain.dynamic_fee.expect("a dynamic fee");
        assert_eq!(dynamic.bin_step_u128, BIN_STEP, "{name}");
        let now = fresh.clock().unix_timestamp as u64;
        let price = on_chain.sqrt_price;
        let pair = open(&fresh, &case).pair();
        // The pool inside its filter period, with a bin step, a
        // reference price and a volatility reference written.
        let written = |bin_step: u128, reference: u128, onto: u128| {
            let mut bench = fresh.clone();
            write(&mut bench, &key, BIN_STEP_AT, &bin_step.to_le_bytes());
            write(&mut bench, &key, REFERENCE_AT, &reference.to_le_bytes());
            write(&mut bench, &key, LAST_UPDATE_AT, &now.to_le_bytes());
            write(
                &mut bench,
                &key,
                VOLATILITY_REFERENCE_AT,
                &onto.to_le_bytes(),
            );
            bench
        };
        let asked = (1_000_000_000, Mode::ExactIn);

        // The table.
        for bin_step in [
            1,
            2,
            1_000,
            16_000,
            16_500,
            17_000,
            20_000,
            (1 << 20) - 1,
            1 << 20,
            BIN_STEP,
        ] {
            for reference in [
                1,
                5,
                (price / 10_000_000_000_000_000).max(1),
                price / 1_000_000_000_000_000,
                price / 1_000_000_000_000,
                price,
                price.saturating_mul(1_000_000_000_000),
                price.saturating_mul(100_000_000_000_000),
                price.saturating_mul(10_000_000_000_000_000),
            ] {
                for onto in [dynamic.volatility_reference, u128::MAX] {
                    let bench = written(bin_step, reference, onto);
                    for input in [pair.quote.mint, pair.base.mint] {
                        let what = format!(
                            "{name}: a bin step of {bin_step}, a reference of {reference}, onto \
                             {onto}: {input}"
                        );
                        if paid_or_refused_by_both(
                            name, &what, &case, &fresh, &bench, &input, asked,
                        ) {
                            paid += 1;
                        } else {
                            refused += 1;
                        }
                    }
                }
            }
        }

        for input in [pair.quote.mint, pair.base.mint] {
            let quoted = |bench: &Bench| {
                let pool = open(bench, &case);
                match quote(bench, &*pool, &input, asked.0, asked.1, Walk::WIDEST) {
                    Ok(_) => true,
                    Err(Refusal::NoDepth) => false,
                    Err(other) => panic!("{name}: {input}: {other}"),
                }
            };
            let either_side = |what: &str, some: &Bench, none: &Bench| {
                assert!(
                    paid_or_refused_by_both(name, what, &case, &fresh, some, &input, asked),
                    "{what}: the last one quoted"
                );
                assert!(
                    !paid_or_refused_by_both(name, what, &case, &fresh, none, &input, asked),
                    "{what}: the first one not quoted"
                );
            };
            // The sum, at the program's own bin step and the recorded
            // reference price: the most a count can be added to.
            let onto = |onto: u128| written(BIN_STEP, dynamic.sqrt_price_reference, onto);
            let (some, none) = last_quoted(0, u128::MAX, |sum| quoted(&onto(sum)));
            either_side(
                &format!("{name}: {input}: a volatility reference of {some}, and one more"),
                &onto(some),
                &onto(none),
            );
            // What was added is a count, doubled, in basis points.
            let added = u128::MAX - some;
            assert!(added > 0 && added % 20_000 == 0, "{name}: {input}: {added}");
            lines.push((name, "added to the volatility reference", added));
            // The count in basis points, at a bin step of 1 and onto
            // nothing: the furthest reference above the price.
            let far = |reference: u128| written(1, reference, 0);
            let (some, none) = last_quoted(price, u128::MAX, |reference| quoted(&far(reference)));
            either_side(
                &format!("{name}: {input}: a reference of {some}, and one more"),
                &far(some),
                &far(none),
            );
            lines.push((name, "the furthest reference at a bin step of 1", some));
            // The sum at a bin step of 2¹⁵, where a count can pass 128
            // bits beside a volatility reference of less than half of
            // them. The reference price is the furthest from the pool's
            // that is still counted from: above it, or, where every
            // price above is counted, under it. And on the pool of a
            // range of prices, where that reference is all but 2⁶⁴ times
            // the price: at 39,999, the last bin step where it can, and
            // at 40,000, the first where it cannot.
            let ranged = on_chain.collect_fee_mode != 2;
            for (bin_step, under_half, line) in [
                (
                    1u128 << 15,
                    true,
                    "the largest volatility reference at a bin step of 32,768",
                ),
                (
                    39_999,
                    true,
                    "the largest volatility reference at a bin step of 39,999",
                ),
                (
                    40_000,
                    false,
                    "the largest volatility reference at a bin step of 40,000",
                ),
            ] {
                if !ranged && bin_step != 1 << 15 {
                    continue;
                }
                let wide = |reference: u128, onto: u128| written(bin_step, reference, onto);
                let counted = |reference: u128| quoted(&wide(reference, 0));
                let furthest = if counted(u128::MAX) {
                    price - last_quoted(0, price - 1, |under| counted(price - under)).0
                } else {
                    last_quoted(price, u128::MAX, counted).0
                };
                let (some, none) = last_quoted(0, u128::MAX, |sum| quoted(&wide(furthest, sum)));
                either_side(
                    &format!(
                        "{name}: {input}: a bin step of {bin_step}, a reference of {furthest}: \
                         a volatility reference of {some}, and one more"
                    ),
                    &wide(furthest, some),
                    &wide(furthest, none),
                );
                assert_eq!(
                    none < 1 << 127,
                    under_half,
                    "{name}: {input}: a bin step of {bin_step}: {none}, and half of 128 bits"
                );
                lines.push((name, line, some));
            }
        }

        // The sum, onto what the reduction factor keeps of the
        // accumulator. From the end of the filter period the count is
        // from the price in the account, and is added to what is kept
        // until the decay period, and to nothing from then on. On the
        // constant product, where that price prices nothing: at a bin
        // step of 1, the furthest price above the pool's own whose count
        // still fits, between the two periods and past them. Between
        // them it is the nearer, by what is kept.
        if on_chain.collect_fee_mode == 2 {
            let (filter, decay) = (
                u64::from(dynamic.filter_period),
                u64::from(dynamic.decay_period),
            );
            for input in [pair.quote.mint, pair.base.mint] {
                let far = |stored: u128, elapsed: u64| {
                    let mut bench = fresh.clone();
                    write(&mut bench, &key, BIN_STEP_AT, &1u128.to_le_bytes());
                    write(
                        &mut bench,
                        &key,
                        LAST_UPDATE_AT,
                        &(now - elapsed).to_le_bytes(),
                    );
                    write(&mut bench, &key, SQRT_PRICE_AT, &stored.to_le_bytes());
                    // An accumulator of which what is kept weighs on the
                    // sum, with the bin step in basis points at nothing,
                    // so that the variable fee, which squares their
                    // product, is nothing.
                    write(&mut bench, &key, BIN_STEP_BPS_AT, &0u16.to_le_bytes());
                    write(
                        &mut bench,
                        &key,
                        ACCUMULATOR_AT,
                        &(1u128 << 100).to_le_bytes(),
                    );
                    bench
                };
                let mut furthest = Vec::new();
                for (elapsed, when) in [(filter, "between the periods"), (decay, "past them")] {
                    let (some, none) = last_quoted(price, u128::MAX, |stored| {
                        let bench = far(stored, elapsed);
                        let pool = open(&bench, &case);
                        match quote(&bench, &*pool, &input, asked.0, asked.1, Walk::WIDEST) {
                            Ok(_) => true,
                            Err(Refusal::NoDepth) => false,
                            Err(other) => panic!("{name}: {input}: {other}"),
                        }
                    });
                    let what = format!(
                        "{name}: {input}: a price of {some} in the account {when}, and one more"
                    );
                    assert!(
                        paid_or_refused_by_both(
                            name,
                            &what,
                            &case,
                            &fresh,
                            &far(some, elapsed),
                            &input,
                            asked
                        ),
                        "{what}: the last one quoted"
                    );
                    assert!(
                        !paid_or_refused_by_both(
                            name,
                            &what,
                            &case,
                            &fresh,
                            &far(none, elapsed),
                            &input,
                            asked
                        ),
                        "{what}: the first one not quoted"
                    );
                    furthest.push(some);
                }
                assert!(furthest[0] < furthest[1], "{name}: {input}: {furthest:?}");
                lines.push((
                    name,
                    "the furthest price in the account between the periods",
                    furthest[0],
                ));
                lines.push((
                    name,
                    "the furthest price in the account past them",
                    furthest[1],
                ));
            }
        }

        // Before the swap: from the end of the filter period to the
        // decay period the program takes what the reduction factor keeps
        // of the accumulator, a product it holds to 128 bits. Written:
        // the largest accumulator there is, with the bin step in basis
        // points at nothing, so that the variable fee, which squares
        // their product, still computes. Refused between the two periods
        // and paid either side of them.
        let (filter, decay) = (
            u64::from(dynamic.filter_period),
            u64::from(dynamic.decay_period),
        );
        assert!(0 < filter && filter < decay, "{name}");
        for (elapsed, kept) in [
            (0, true),
            (filter - 1, true),
            (filter, false),
            (decay - 1, false),
            (decay, true),
        ] {
            let mut bench = fresh.clone();
            write(&mut bench, &key, BIN_STEP_BPS_AT, &0u16.to_le_bytes());
            write(&mut bench, &key, ACCUMULATOR_AT, &u128::MAX.to_le_bytes());
            write(
                &mut bench,
                &key,
                LAST_UPDATE_AT,
                &(now - elapsed).to_le_bytes(),
            );
            for input in [pair.quote.mint, pair.base.mint] {
                let what = format!(
                    "{name}: the largest accumulator, {elapsed} seconds after the last update: \
                     {input}"
                );
                assert_eq!(
                    paid_or_refused_by_both(name, &what, &case, &fresh, &bench, &input, asked),
                    kept,
                    "{what}"
                );
            }
        }

        // The doubling of the count from the price before. Only a
        // constant product can have the price in its account written
        // away from the price it trades at. The swap that gives token a
        // leaves a price under 2⁶³ times 8, and the one that gives
        // token b a price over it; both leave one over 2⁶³ times 5.
        if on_chain.collect_fee_mode == 2 {
            let (gives_a, gives_b) = (pair.base.mint, pair.quote.mint);
            for (stored, bin_step, input, counted) in [
                (5u128, 1u128, gives_a, false),
                (5, 1, gives_b, false),
                (5, 2, gives_a, true),
                (5, 2, gives_b, true),
                (8, 1, gives_a, true),
                (8, 1, gives_b, false),
                (8, 2, gives_a, true),
                (8, 2, gives_b, true),
            ] {
                let mut bench = written(
                    bin_step,
                    dynamic.sqrt_price_reference,
                    dynamic.volatility_reference,
                );
                write(&mut bench, &key, SQRT_PRICE_AT, &stored.to_le_bytes());
                let what = format!(
                    "{name}: a price of {stored} in the account, a bin step of {bin_step}: {input}"
                );
                assert_eq!(
                    paid_or_refused_by_both(name, &what, &case, &fresh, &bench, &input, asked),
                    counted,
                    "{what}"
                );
            }
        }
    }
    println!("{paid} paid the quote, {refused} refused by both; {lines:?}");
    assert_eq!(
        (paid, refused),
        (308, 412),
        "paid the quote, refused by both"
    );
    let (ranged, constant) = (
        "meteora-damm-v2-dynamic-fee",
        "meteora-damm-v2-compounding-dynamic",
    );
    let (added, furthest, between, past, largest) = (
        "added to the volatility reference",
        "the furthest reference at a bin step of 1",
        "the furthest price in the account between the periods",
        "the furthest price in the account past them",
        "the largest volatility reference at a bin step of 32,768",
    );
    let (last_under_half, first_over_half) = (
        "the largest volatility reference at a bin step of 39,999",
        "the largest volatility reference at a bin step of 40,000",
    );
    assert_eq!(
        lines,
        [
            (ranged, added, 34_680_000),
            (ranged, furthest, 8_190_515_201_860_722_873_183_399_071_017),
            (
                ranged,
                largest,
                132_590_492_579_545_358_333_413_753_331_390_631_455
            ),
            (
                ranged,
                last_under_half,
                170_136_929_824_541_821_824_869_713_130_381_351_455
            ),
            (
                ranged,
                first_over_half,
                170_141_183_460_469_231_740_910_675_752_738_891_455
            ),
            (ranged, added, 5_080_000),
            (ranged, furthest, 6_806_413_904_769_906_576_469_507_547_870),
            (
                ranged,
                largest,
                132_590_492_579_545_358_333_413_753_331_390_631_455
            ),
            (
                ranged,
                last_under_half,
                170_136_929_824_541_821_824_869_713_130_381_351_455
            ),
            (
                ranged,
                first_over_half,
                170_141_183_460_469_231_740_910_675_752_738_891_455
            ),
            (constant, added, 1_300_000),
            (
                constant,
                furthest,
                71_553_750_839_735_505_940_744_236_838_271_486
            ),
            (
                constant,
                largest,
                165_590_592_409_865_640_325_189_937_284_782_231_455
            ),
            (constant, added, 21_040_000),
            (
                constant,
                furthest,
                64_319_740_070_200_564_241_446_558_783_807_407
            ),
            (
                constant,
                largest,
                143_994_097_663_734_805_925_058_896_510_326_931_455
            ),
            (
                constant,
                between,
                71_553_750_808_502_087_592_675_818_233_740_583
            ),
            (
                constant,
                past,
                71_553_750_941_781_334_693_664_700_110_306_991
            ),
            (
                constant,
                between,
                64_319_739_883_605_053_919_555_826_017_220_600
            ),
            (
                constant,
                past,
                64_319_740_003_409_905_636_703_496_519_253_034
            ),
        ],
        "the lines, to the unit"
    );
}

/// **A share of the fee above the whole, and a pool with no liquidity,
/// have no quote.** Written states: the program writes no share above
/// the whole.
///
/// The program splits every fee: the protocol's part first, a percentage;
/// of the rest, on a pool that keeps a share, the pool's, in basis
/// points; and what is left it shares out over the pool's liquidity. A
/// part above what it is taken from, and a liquidity of nothing to share
/// over, stop the swap (`MathOverflow`).
///
/// - The protocol's percentage at 100, 101 and 255, on a pool of a range
///   of prices and on a constant product; the pool's share at 10,000,
///   10,001 and 65,535 basis points on the constant product. At the whole
///   every swap of the ladder is paid. Over it a swap is refused from the
///   first fee whose part, rounded down, passes it: the module's quotes
///   find the last amount that is quoted, the program pays it, and
///   refuses one atom more.
/// - Liquidity at nothing and at one unit: with none every swap is
///   refused by both, on either curve, on a pool of a range of prices
///   by a panic of the program's own arithmetic, which prices on it;
///   with one unit the constant product, which does not, pays every
///   quote. A pool with no liquidity tells no reserves a swap is priced
///   on (`tracked_reserves`), on either curve, and with one unit it
///   tells them.
#[test]
fn a_share_above_the_whole_and_a_pool_with_no_liquidity_have_no_quote() {
    /// The protocol's percentage, the pool's share in basis points, and
    /// the pool's liquidity.
    const PROTOCOL_PERCENT_AT: usize = 48;
    const COMPOUNDING_BPS_AT: usize = 54;
    const LIQUIDITY_AT: usize = 360;
    let (mut paid, mut refused) = (0, 0);
    let mut lasts = Vec::new();
    for name in ["meteora-damm-v2-only-b", "meteora-damm-v2-compounding"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let constant_product = on_chain.collect_fee_mode == 2;
        let pair = open(&fresh, &case).pair();
        let mut shares: Vec<(&str, usize, Vec<u8>, bool)> = vec![
            (
                "a protocol share of 100%",
                PROTOCOL_PERCENT_AT,
                vec![100],
                true,
            ),
            (
                "a protocol share of 101%",
                PROTOCOL_PERCENT_AT,
                vec![101],
                false,
            ),
            (
                "a protocol share of 255%",
                PROTOCOL_PERCENT_AT,
                vec![255],
                false,
            ),
        ];
        if constant_product {
            assert!(on_chain.compounding_fee_bps > 0, "{name}");
            shares.extend([
                (
                    "a share of 10,000 basis points",
                    COMPOUNDING_BPS_AT,
                    10_000u16.to_le_bytes().to_vec(),
                    true,
                ),
                (
                    "a share of 10,001 basis points",
                    COMPOUNDING_BPS_AT,
                    10_001u16.to_le_bytes().to_vec(),
                    false,
                ),
                (
                    "a share of 65,535 basis points",
                    COMPOUNDING_BPS_AT,
                    u16::MAX.to_le_bytes().to_vec(),
                    false,
                ),
            ]);
        }
        for (share, at, bytes, within) in shares {
            let mut bench = fresh.clone();
            write(&mut bench, &key, at, &bytes);
            let pool = open(&bench, &case);
            for input in [pair.quote.mint, pair.base.mint] {
                let quoted = |amount: u128| {
                    let amount = u64::try_from(amount).unwrap();
                    match quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                        Ok(_) => true,
                        Err(Refusal::NoDepth) => false,
                        Err(other) => panic!("{name}: {share}: {amount} of {input}: {other}"),
                    }
                };
                // The first amount of the ladder the pool prices as
                // recorded: under it a swap pays nothing.
                let (least, _) = priced(&fresh, &*open(&fresh, &case), &input)
                    .unwrap_or_else(|| panic!("{name}: {input}: no size priced"));
                let most = LADDER[LADDER.len() - 1];
                let mut sizes: Vec<u64> = LADDER
                    .into_iter()
                    .filter(|amount| *amount >= least)
                    .collect();
                if !within {
                    // A fee too small for its part to pass it is taken;
                    // from the first that is not, none is.
                    assert!(!quoted(u128::from(most)), "{name}: {share}: {input}");
                    let low = u128::from(least);
                    if quoted(low) {
                        let (some, none) = last_quoted(low, u128::from(most), quoted);
                        sizes = vec![some as u64, none as u64];
                        lasts.push((name, share, some as u64));
                    } else {
                        sizes.truncate(2);
                    }
                }
                for amount in sizes {
                    let what = format!("{name}: {share}: {amount} of {input}");
                    let was_paid = paid_or_refused_by_both(
                        name,
                        &what,
                        &case,
                        &fresh,
                        &bench,
                        &input,
                        (amount, Mode::ExactIn),
                    );
                    assert!(was_paid || !within, "{what}: refused");
                    paid += u32::from(was_paid);
                    refused += u32::from(!was_paid);
                }
            }
        }
        // Liquidity. A pool of a range of prices prices on it: with none
        // the program's own arithmetic panics, which is its refusal
        // there, and that pool is held apart below.
        for (liquidity, trades) in [(0u128, false), (1, true)] {
            if !constant_product {
                continue;
            }
            let mut bench = fresh.clone();
            write(&mut bench, &key, LIQUIDITY_AT, &liquidity.to_le_bytes());
            assert_eq!(
                DammV2Pool::at(key, &bench.chain())
                    .unwrap()
                    .tracked_reserves()
                    .is_ok(),
                trades,
                "{name}: a liquidity of {liquidity}: the reserves a swap is priced on"
            );
            for input in [pair.quote.mint, pair.base.mint] {
                for (amount, mode) in [
                    (1_000_000, Mode::ExactIn),
                    (1_000_000_000, Mode::ExactIn),
                    (50_000_000_000, Mode::ExactIn),
                    (10_000_000, Mode::ExactOut),
                ] {
                    let what = format!(
                        "{name}: a liquidity of {liquidity}: {amount} of {input}, {mode:?}"
                    );
                    let as_recorded = quote(
                        &fresh,
                        &*open(&fresh, &case),
                        &input,
                        amount,
                        mode,
                        Walk::WIDEST,
                    );
                    if as_recorded.is_err() {
                        continue;
                    }
                    let was_paid = paid_or_refused_by_both(
                        name,
                        &what,
                        &case,
                        &fresh,
                        &bench,
                        &input,
                        (amount, mode),
                    );
                    assert_eq!(was_paid, trades, "{what}");
                    paid += u32::from(was_paid);
                    refused += u32::from(!was_paid);
                }
            }
        }
    }
    // A pool of a range of prices with no liquidity: no quote, no
    // reserves a swap is priced on, and the program stops in its own
    // arithmetic. With one unit of it the pool tells its reserves.
    let mut panicked = 0;
    for name in [
        "meteora-damm-v2-only-b",
        "meteora-damm-v2-both-token",
        "meteora-damm-v2-dynamic-fee",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        assert_ne!(state(&fresh, &key).collect_fee_mode, 2, "{name}");
        let mut bench = fresh.clone();
        write(&mut bench, &key, LIQUIDITY_AT, &0u128.to_le_bytes());
        assert_eq!(
            DammV2Pool::at(key, &bench.chain())
                .unwrap()
                .tracked_reserves(),
            Err(Refusal::NoDepth),
            "{name}: a liquidity of 0: the reserves a swap is priced on"
        );
        let mut least = fresh.clone();
        write(&mut least, &key, LIQUIDITY_AT, &1u128.to_le_bytes());
        assert!(
            DammV2Pool::at(key, &least.chain())
                .unwrap()
                .tracked_reserves()
                .is_ok(),
            "{name}: a liquidity of 1: the reserves a swap is priced on"
        );
        let pool = open(&bench, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in [1_000_000, 1_000_000_000] {
                let what = format!("{name}: a liquidity of 0: {amount} of {input}");
                assert_eq!(
                    quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST),
                    Err(Refusal::NoDepth),
                    "{what}"
                );
                let recorded_pool = open(&fresh, &case);
                let req = request(&bench, &*recorded_pool, &input, amount, 0, Mode::ExactIn);
                let why = swap(&mut bench.clone(), &*recorded_pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .outcome
                    .err()
                    .unwrap_or_else(|| panic!("{what}: the program ran it"));
                assert!(
                    why.contains("ProgramFailedToComplete")
                        && why.contains(&format!("Program {} failed", program::PROGRAM))
                        && why.contains("Panicked"),
                    "{what}: {why}"
                );
                panicked += 1;
            }
        }
    }
    assert_eq!(panicked, 12, "swaps the program panics on");
    println!(
        "{paid} paid the quote, {refused} refused by both; the last amounts quoted: {lasts:?}"
    );
    assert_eq!((paid, refused), (49, 26), "paid the quote, refused by both");
    let (ranged, constant) = ("meteora-damm-v2-only-b", "meteora-damm-v2-compounding");
    assert_eq!(
        lasts,
        [
            (ranged, "a protocol share of 101%", 9_801),
            (ranged, "a protocol share of 101%", 7_092_135),
            (constant, "a protocol share of 101%", 6_600),
            (constant, "a protocol share of 101%", 351_391),
            (constant, "a share of 10,001 basis points", 833_200),
            (constant, "a share of 10,001 basis points", 44_353_903),
        ],
        "the last amounts quoted"
    );
}

/// **The share of a fee a pool keeps must fit what it tracks of token
/// b.** A swap that gives token b adds to it what comes in less the fee,
/// and then the share of the fee the pool keeps: the program refuses the
/// swap where the second sum is past the most a balance can be
/// (`MathOverflow`), also where the first is not.
///
/// Written: the compounding pool tracking 1,000,000,007 atoms of token b
/// less than the most there is. The module's quotes find the largest
/// amount of token b it prices; the program pays its quote, and refuses
/// one atom more, whose input less the fee still fits and whose kept
/// share does not.
#[test]
fn the_share_a_pool_keeps_must_fit_what_it_tracks() {
    const ROOM: u64 = 1_000_000_007;
    let name = "meteora-damm-v2-compounding";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let tracked = u64::MAX - ROOM;
    let mut bench = fresh.clone();
    write(&mut bench, &key, TRACKED_B_AT, &tracked.to_le_bytes());
    let pool = open(&bench, &case);
    let input = pool.pair().quote.mint;
    let quoted = |amount: u128| {
        let amount = u64::try_from(amount).unwrap();
        quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
    };
    let (some, none) = last_quoted(1_000_000, 2 * u128::from(ROOM), |amount| {
        match quoted(amount) {
            Ok(_) => true,
            Err(Refusal::NoDepth) => false,
            Err(other) => panic!("{name}: {amount}: {other}"),
        }
    });
    let (some, none) = (some as u64, none as u64);
    // What comes in less the fee fits on both sides of the line; with
    // the share the pool keeps, on one.
    let fee = quoted(u128::from(some)).unwrap().fee_amount;
    let kept = fee - kept(&state(&bench, &key), fee) as u64;
    assert!(kept > 0, "{name}: the pool keeps a share");
    assert_eq!(
        some - fee + kept,
        ROOM,
        "{name}: {some}: all the room there is"
    );
    assert!(
        none - fee <= ROOM,
        "{name}: {none}: the input less its fee fits"
    );
    let what = format!("{name}: tracking {tracked} of token b");
    assert!(paid_or_refused_by_both(
        name,
        &what,
        &case,
        &fresh,
        &bench,
        &input,
        (some, Mode::ExactIn)
    ));
    assert_eq!(state(&bench, &key).token_b_amount, tracked);
    assert!(!paid_or_refused_by_both(
        name,
        &what,
        &case,
        &fresh,
        &bench,
        &input,
        (none, Mode::ExactIn)
    ));
    println!("{name}: {some} of token b is the last amount paid");
    assert_eq!(
        some, 1_013_993_113,
        "the last amount of token b the pool takes"
    );
}

/// **The ratio under the root of a constant product's price is rounded
/// down, and so is the root.** For most amounts either rounding of
/// `b · 2¹²⁸ / a` has the same root. Written: the compounding pool
/// tracking amounts that a swap of one atom of token a, which pays
/// nothing, leaves at a pair whose ratio, rounded up, is a square, so
/// that its root rounded down is one less. The price the program writes
/// is the one less, which is the module's. Two pairs: one with less of
/// token b than of token a, whose ratio is under 128 bits, and one with
/// more, whose ratio is past them and its root just short of a whole
/// number.
#[test]
fn the_ratio_under_a_constant_products_price_is_rounded_down() {
    let name = "meteora-damm-v2-compounding";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    for (a, b, rounded_up) in [
        (
            13_646_606_416_243_480_650u64,
            5_362_623_096_017_340_757u64,
            11_563_678_976_317_780_023u128,
        ),
        (
            10_274_660_223_839_492_867,
            11_912_457_610_577_106_612,
            19_862_626_317_371_165_311,
        ),
    ] {
        // One atom of token a in takes out what the product gives for
        // it, all of which is fee: none where the pool tracks less of
        // token b than of token a, one atom where it tracks more.
        let taken = b / a;
        assert!(taken <= 1, "{a} {b}");
        let mut bench = fresh.clone();
        write(&mut bench, &key, TRACKED_A_AT, &(a - 1).to_le_bytes());
        write(&mut bench, &key, TRACKED_B_AT, &(b + taken).to_le_bytes());
        let pool = open(&bench, &case);
        let input = pool.pair().base.mint;
        let what = format!("{name}: left tracking {a} and {b} by one atom of {input}");
        assert_eq!(
            quote(&bench, &*pool, &input, 1, Mode::ExactIn, Walk::WIDEST),
            Err(Refusal::NoDepth),
            "{what}"
        );
        let req = request(&bench, &*pool, &input, 1, 0, Mode::ExactIn);
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            (
                -ran.outcome.token_delta(&ran.leg.source),
                ran.outcome.token_delta(&ran.leg.destination)
            ),
            (1, 0),
            "{what}"
        );
        let left = state(&bench, &key);
        assert_eq!((left.token_a_amount, left.token_b_amount), (a, b), "{what}");
        assert_eq!(left.sqrt_price, rounded_up - 1, "{what}: the price written");
        assert_eq!(
            constant_product_sqrt_price(a, b),
            Some(left.sqrt_price),
            "{what}: the module's price"
        );
    }
}

/// **The price of a pair whose ratio is a square is its root, to the
/// unit.** Where `b · 2¹²⁸ / a` is the square of a whole number the
/// program writes that number, and so does the module: a root that is
/// brought down by one where its square is no more than the ratio would
/// be one short exactly there.
///
/// Written: the compounding pool tracking such a pair. One atom of token
/// b comes in, all of it fee and none of it the pool's to keep: the swap
/// pays nothing, which the module does not quote, leaves the pair as it
/// was, and the program writes the pair's price. Eight pairs whose ratio
/// is past 128 bits, where the module finds the root in two steps, and
/// two under them.
#[test]
fn the_price_of_a_pair_whose_ratio_is_a_square_is_its_root() {
    let name = "meteora-damm-v2-compounding";
    let (_, case, fresh) = recorded(name).remove(0);
    let key = pool_of(&case);
    let mut past_128_bits = 0;
    for (a, b, root) in [
        (1u64, 1u64, 1u128 << 64),
        (1, 4, 1 << 65),
        (3, 12, 1 << 65),
        (1, 9, 3 << 64),
        (1_000, 16_000, 1 << 66),
        (7, 343, 7 << 64),
        (1, 1 << 62, 1 << 95),
        (38_229_223_639_443, 152_916_894_557_772, 1 << 65),
        (4, 1, 1 << 63),
        (16_000, 1_000, 1 << 62),
    ] {
        let mut bench = fresh.clone();
        write(&mut bench, &key, TRACKED_A_AT, &a.to_le_bytes());
        write(&mut bench, &key, TRACKED_B_AT, &b.to_le_bytes());
        let pool = open(&bench, &case);
        let input = pool.pair().quote.mint;
        let what = format!("{name}: tracking {a} and {b}: one atom of {input}");
        assert_eq!(
            quote(&bench, &*pool, &input, 1, Mode::ExactIn, Walk::WIDEST),
            Err(Refusal::NoDepth),
            "{what}"
        );
        let req = request(&bench, &*pool, &input, 1, 0, Mode::ExactIn);
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            (
                -ran.outcome.token_delta(&ran.leg.source),
                ran.outcome.token_delta(&ran.leg.destination)
            ),
            (1, 0),
            "{what}"
        );
        let left = state(&bench, &key);
        assert_eq!((left.token_a_amount, left.token_b_amount), (a, b), "{what}");
        assert_eq!(left.sqrt_price, root, "{what}: the price written");
        assert_eq!(
            constant_product_sqrt_price(a, b),
            Some(root),
            "{what}: the module's price"
        );
        // A ratio of one or more is past 128 bits.
        past_128_bits += u32::from(b >= a);
    }
    assert_eq!(past_128_bits, 8, "pairs whose ratio is past 128 bits");
}

/// **The protocol's part of a fee must fit beside what the protocol has
/// accumulated of that token.** A pool's account holds, for each token,
/// the protocol's part of the fees charged so far that nobody has
/// collected. The program adds a swap's part to the one of the token the
/// fee is taken in, and refuses the swap where the sum is past the most
/// a balance can be (`MathOverflow`). No recorded pool is near it: the
/// state is written.
///
/// On a pool that takes its fee from the output of a swap, on one that
/// takes it in token b and on one priced on a constant product, each way
/// and in each mode: the part is the protocol's percentage of the fee
/// the module's quote states, rounded down. With the accumulated fee of
/// that token written to leave exactly that much room, the program pays
/// the quote to the atom and leaves the accumulated fee at the most
/// there is; with one atom less room the module has no quote and the
/// program refuses the swap; and with the other token's accumulated fee
/// at the most there is the program pays the quote all the same, and
/// leaves that one as it was: the sum is of the fee's own token. Where
/// no size of the ladder has a fee that leaves the protocol an atom, a
/// part of nothing fits beside the most there is: with both accumulated
/// fees at it, the program pays the quote of the largest size the pool
/// prices.
#[test]
fn the_protocols_part_of_a_fee_must_fit_beside_what_it_has_accumulated() {
    /// What the protocol has accumulated of token a and of token b.
    const PROTOCOL_A_FEE_AT: usize = 392;
    const PROTOCOL_B_FEE_AT: usize = 400;
    let (mut paid, mut refused, mut no_part) = (0, 0, 0);
    let mut parts = Vec::new();
    for name in [
        "meteora-damm-v2-both-token",
        "meteora-damm-v2-only-b",
        "meteora-damm-v2-compounding",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let percent = u64::from(on_chain.protocol_fee_percent);
        assert!(percent > 0, "{name}: the protocol takes a part");
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let accumulated = |bench: &Bench, of_a: bool| {
            let pool = state(bench, &key);
            if of_a {
                pool.protocol_a_fee
            } else {
                pool.protocol_b_fee
            }
        };
        for (input, gives_a) in [(pair.quote.mint, false), (pair.base.mint, true)] {
            // The first size of the ladder, from a billion atoms, whose
            // fee leaves the protocol a part of an atom or more; and
            // what it pays, pinned.
            let with_a_part = LADDER
                .into_iter()
                .filter(|size| *size >= 1_000_000_000)
                .find_map(|size| {
                    quote(&fresh, &*pool, &input, size, Mode::ExactIn, Walk::WIDEST)
                        .ok()
                        .filter(|quoted| quoted.fee_amount * percent / 100 > 0)
                        .map(|quoted| (size, quoted.amount))
                });
            let Some((size, pays)) = with_a_part else {
                // No size leaves the protocol a part: with both tokens'
                // accumulated fees at the most there is, the largest
                // size is paid its quote, and they are as they were.
                let size = LADDER
                    .into_iter()
                    .rev()
                    .find(|size| {
                        quote(&fresh, &*pool, &input, *size, Mode::ExactIn, Walk::WIDEST).is_ok()
                    })
                    .unwrap_or_else(|| panic!("{name}: {input}: no size priced"));
                let mut bench = fresh.clone();
                write(&mut bench, &key, PROTOCOL_A_FEE_AT, &u64::MAX.to_le_bytes());
                write(&mut bench, &key, PROTOCOL_B_FEE_AT, &u64::MAX.to_le_bytes());
                held(name, &case, &mut bench, &input, size, Mode::ExactIn);
                assert_eq!(
                    (accumulated(&bench, true), accumulated(&bench, false)),
                    (u64::MAX, u64::MAX),
                    "{name}: {size} of {input}: accumulated after the swap"
                );
                no_part += 1;
                continue;
            };
            for (amount, mode) in [(size, Mode::ExactIn), (pays, Mode::ExactOut)] {
                let what = format!("{name}: {amount} of {input}, {mode:?}");
                let quoted = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                // The fee is in token a only where it is taken from an
                // output of token a.
                let fee_in_a = quoted.fee_mint == pair.base.mint;
                assert_eq!(
                    fee_in_a,
                    on_chain.collect_fee_mode == 0 && !gives_a,
                    "{what}: the token of the fee"
                );
                let (fees, others) = if fee_in_a {
                    (PROTOCOL_A_FEE_AT, PROTOCOL_B_FEE_AT)
                } else {
                    (PROTOCOL_B_FEE_AT, PROTOCOL_A_FEE_AT)
                };
                let part = quoted.fee_amount * percent / 100;
                assert!(part > 0, "{what}: a part");
                parts.push((name, gives_a, amount, mode == Mode::ExactIn, part));
                let written = |at: usize, accumulated: u64| {
                    let mut bench = fresh.clone();
                    write(&mut bench, &key, at, &accumulated.to_le_bytes());
                    bench
                };
                // All the room there is: paid, and none is left.
                let mut bench = written(fees, u64::MAX - part);
                assert_eq!(
                    quote(
                        &bench,
                        &*open(&bench, &case),
                        &input,
                        amount,
                        mode,
                        Walk::WIDEST
                    ),
                    Ok(quoted),
                    "{what}: with all the room there is"
                );
                held(name, &case, &mut bench, &input, amount, mode);
                assert_eq!(
                    accumulated(&bench, fee_in_a),
                    u64::MAX,
                    "{what}: accumulated after the swap"
                );
                paid += 1;
                // One atom less room: refused by both.
                assert!(
                    !paid_or_refused_by_both(
                        name,
                        &what,
                        &case,
                        &fresh,
                        &written(fees, u64::MAX - part + 1),
                        &input,
                        (amount, mode)
                    ),
                    "{what}: one atom less room"
                );
                refused += 1;
                // The other token's is not added to.
                let mut bench = written(others, u64::MAX);
                held(name, &case, &mut bench, &input, amount, mode);
                assert_eq!(
                    accumulated(&bench, !fee_in_a),
                    u64::MAX,
                    "{what}: the other token's accumulated fee after the swap"
                );
                paid += 1;
            }
        }
    }
    println!(
        "{paid} paid the quote, {refused} refused by both, {no_part} with no part; the \
         protocol's parts: {parts:?}"
    );
    assert_eq!(
        (paid, refused, no_part),
        (20, 10, 1),
        "paid the quote, refused by both; ways no size leaves the protocol a part"
    );
    let (output, only_b, constant) = (
        "meteora-damm-v2-both-token",
        "meteora-damm-v2-only-b",
        "meteora-damm-v2-compounding",
    );
    // The pool, whether the swap gives token a, its amount, whether
    // that is its input, and the protocol's part of its fee.
    assert_eq!(
        parts,
        [
            (output, false, 1_000_000_000, true, 68_515_762_499),
            (output, false, 285_139_764_936_311, false, 68_515_762_499),
            (only_b, false, 1_000_000_000, true, 2_020_000),
            (only_b, false, 644_842_320_349, false, 2_020_000),
            (only_b, true, 1_000_000_000, true, 2_791),
            (only_b, true, 1_367_924, false, 2_791),
            (constant, false, 1_000_000_000, true, 3_000_000),
            (constant, false, 52_362_760_320, false, 3_000_000),
            (constant, true, 1_000_000_000, true, 56_354),
            (constant, true, 18_503_048, false, 56_354),
        ],
        "the protocol's part of each swap's fee"
    );
}

/// `a + b`, of two little-endian numbers of one length, wrapping at that
/// length.
fn wrapping_sum(a: &[u8], b: &[u8]) -> Vec<u8> {
    assert_eq!(a.len(), b.len());
    let mut carry = 0u16;
    a.iter()
        .zip(b)
        .map(|(x, y)| {
            let sum = u16::from(*x) + u16::from(*y) + carry;
            carry = sum >> 8;
            sum as u8
        })
        .collect()
}

/// `a − b`, likewise.
fn wrapping_difference(a: &[u8], b: &[u8]) -> Vec<u8> {
    let negated: Vec<u8> = b.iter().map(|byte| !byte).collect();
    let mut one = vec![0u8; b.len()];
    one[0] = 1;
    wrapping_sum(a, &wrapping_sum(&negated, &one))
}

/// **The other sums a swap adds to stop no swap.** Beside the protocol's
/// accumulated fee, a swap adds to three numbers of the pool's account,
/// each of the token its fee is taken in: the fee per unit of liquidity,
/// of 256 bits, and the pool's own counts of the fees charged so far, the
/// ones its liquidity was paid, of 128 bits, and the protocol's, of 64.
/// The program adds to them with no limit: at the most their bits hold
/// they wrap around. The module reads none of them.
///
/// On four pools, each way at the largest size of the ladder the pool
/// prices, and with that swap's output pinned. The swap on the pool as
/// recorded says what it adds to each. Then, with each of the three
/// written at the most its bits hold, one at a time and all three
/// together: the program pays the module's quote to the atom, and leaves
/// the number at what the swap adds to it less one, wrapped. With the
/// other token's three at the most there is, and with what the pool's
/// partner has accumulated of either token there too, it pays the same
/// and leaves them as they were: a swap adds nothing to them.
#[test]
fn the_other_sums_a_swap_adds_to_stop_no_swap() {
    /// The three sums, of token a and of token b, and their length: the
    /// fee per unit of liquidity, the pool's count of the fees its
    /// liquidity was paid, and its count of the protocol's.
    const SUMS: [(usize, usize, usize); 3] = [(488, 520, 32), (568, 584, 16), (600, 608, 8)];
    /// What the pool's partner has accumulated of token a and of token b.
    const PARTNERS: [(usize, usize); 2] = [(408, 8), (416, 8)];
    let read = |bench: &Bench, key: &Address, (at, len): (usize, usize)| {
        bench.account(key).unwrap().data[at..at + len].to_vec()
    };
    let (mut paid, mut wrapped) = (0, 0);
    for name in [
        "meteora-damm-v2-both-token",
        "meteora-damm-v2-only-b",
        "meteora-damm-v2-compounding",
        "meteora-damm-v2-dynamic-fee",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let size = LADDER
                .into_iter()
                .rev()
                .find(|size| {
                    quote(&fresh, &*pool, &input, *size, Mode::ExactIn, Walk::WIDEST).is_ok()
                })
                .unwrap_or_else(|| panic!("{name}: {input}: no size priced"));
            let pays = quote(&fresh, &*pool, &input, size, Mode::ExactIn, Walk::WIDEST).unwrap();
            for (amount, mode) in [(size, Mode::ExactIn), (pays.amount, Mode::ExactOut)] {
                let what = format!("{name}: {amount} of {input}, {mode:?}");
                let quoted = quote(&fresh, &*pool, &input, amount, mode, Walk::WIDEST)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let fee_in_a = quoted.fee_mint == pair.base.mint;
                // The sums of the fee's token, and of the other one.
                let (fees, others): (Vec<_>, Vec<_>) = SUMS
                    .into_iter()
                    .map(|(a, b, len)| {
                        if fee_in_a {
                            ((a, len), (b, len))
                        } else {
                            ((b, len), (a, len))
                        }
                    })
                    .unzip();
                // As recorded: what the swap adds to each.
                let mut bench = fresh.clone();
                held(name, &case, &mut bench, &input, amount, mode);
                paid += 1;
                let added: Vec<Vec<u8>> = fees
                    .iter()
                    .map(|sum| {
                        wrapping_difference(&read(&bench, &key, *sum), &read(&fresh, &key, *sum))
                    })
                    .collect();
                assert!(
                    added[..2]
                        .iter()
                        .all(|added| added.iter().any(|byte| *byte != 0)),
                    "{what}: the swap adds to the fee per unit of liquidity and to the pool's \
                     count of it"
                );
                for sum in others.iter().copied().chain(PARTNERS) {
                    assert_eq!(
                        read(&bench, &key, sum),
                        read(&fresh, &key, sum),
                        "{what}: the bytes at {}",
                        sum.0
                    );
                }
                // Each at the most its bits hold, and all three: paid, and
                // wrapped.
                let alone = (0..fees.len()).map(|only| vec![only]);
                for full in alone.chain([(0..fees.len()).collect()]) {
                    let mut bench = fresh.clone();
                    for at in &full {
                        let (at, len) = fees[*at];
                        write(&mut bench, &key, at, &vec![0xFF; len]);
                    }
                    held(name, &case, &mut bench, &input, amount, mode);
                    paid += 1;
                    for at in 0..fees.len() {
                        let was = if full.contains(&at) {
                            vec![0xFF; fees[at].1]
                        } else {
                            read(&fresh, &key, fees[at])
                        };
                        assert_eq!(
                            read(&bench, &key, fees[at]),
                            wrapping_sum(&was, &added[at]),
                            "{what}: the bytes at {} after the swap, {full:?} at the most",
                            fees[at].0
                        );
                        wrapped += u32::from(full.contains(&at));
                    }
                }
                // The other token's, and the partner's: paid, and as they
                // were.
                let mut bench = fresh.clone();
                for (at, len) in others.iter().copied().chain(PARTNERS) {
                    write(&mut bench, &key, at, &vec![0xFF; len]);
                }
                held(name, &case, &mut bench, &input, amount, mode);
                paid += 1;
                for (at, len) in others.iter().copied().chain(PARTNERS) {
                    assert_eq!(
                        read(&bench, &key, (at, len)),
                        vec![0xFF; len],
                        "{what}: the bytes at {at} after the swap"
                    );
                }
            }
        }
    }
    assert_eq!(
        (paid, wrapped),
        (96, 96),
        "swaps paid the quote, sums left wrapped"
    );
}

/// **A pool of a layout nobody knows has no quote, and the program takes
/// no swap on it.** One byte of a pool's account says which layout it is
/// of, and the program knows two: a pool from before the tracked
/// amounts, and one that has them. Written with any other number (2, 128
/// and 255), a state the program does not write: the module does not
/// open the pool, nor open it again (`unsupported`, as every other kind
/// it does not know), and the program refuses the leg built on the pool
/// as recorded, each way and in each mode, with its own error for a
/// number that is not one of a kind's (`TypeCastFailed`).
#[test]
fn a_pool_of_a_layout_nobody_knows_is_refused_by_both() {
    /// The byte that says which layout the account is of.
    const LAYOUT_AT: usize = 696;
    /// The program's own error for a number that is none of a kind's.
    const TYPE_CAST_FAILED: u32 = 6_007;
    let unknown = Refusal::Unsupported("a kind of pool this module does not know");
    let mut refused = 0;
    for name in [
        "meteora-damm-v2-both-token",
        "meteora-damm-v2-only-b",
        "meteora-damm-v2-compounding",
        "meteora-damm-v2-dynamic-fee",
    ] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        assert_eq!(
            state(&fresh, &key).layout_version,
            1,
            "{name}: the recorded layout"
        );
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for layout in [2u8, 0x80, 0xFF] {
            let mut written = fresh.clone();
            write(&mut written, &key, LAYOUT_AT, &[layout]);
            assert_eq!(
                MODULE
                    .open(&Candidate::account(key), &written.chain())
                    .err(),
                Some(unknown.clone()),
                "{name}: a layout of {layout}"
            );
            assert_eq!(
                pool.reopen(&written.chain()).map(|again| again.err()),
                Some(Some(unknown.clone())),
                "{name}: a layout of {layout}, opened again"
            );
            for input in [pair.quote.mint, pair.base.mint] {
                let pays = quote(
                    &fresh,
                    &*pool,
                    &input,
                    1_000_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST,
                )
                .unwrap_or_else(|refusal| panic!("{name}: {input}: {refusal}"));
                // The leg of the pool as recorded, with the loosest
                // limit there is.
                for (amount_in, amount_out, mode) in [
                    (1_000_000_000, 0, Mode::ExactIn),
                    (u64::MAX / 4, pays.amount, Mode::ExactOut),
                ] {
                    let what = format!("{name}: a layout of {layout}: {input}, {mode:?}");
                    let req = request(&written, &*pool, &input, amount_in, amount_out, mode);
                    let why = swap(&mut written.clone(), &*pool, &req)
                        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                        .outcome
                        .err()
                        .unwrap_or_else(|| panic!("{what}: the program ran it"));
                    assert!(
                        is_the_venues(&why, &program::PROGRAM, TYPE_CAST_FAILED),
                        "{what}: {why}"
                    );
                    refused += 1;
                }
            }
        }
    }
    assert_eq!(refused, 48, "swaps the program refuses for the layout");
}

/// **A frozen vault is refused by the program, and keeps its quote**: a
/// quote reads none of the pool's vaults, and the module's page says so.
/// Either vault of two recorded pools, written frozen by its mint's
/// issuer, the mint given a freeze authority where it has none (of the
/// four, only the vault of USD Coin is of a mint that has one): the module
/// quotes each way, and the program refuses the swap with the token
/// program's own error for it (`AccountFrozen`).
#[test]
fn a_frozen_vault_is_refused_by_the_program_and_keeps_its_quote() {
    // The token program's own error for a frozen account, the same under
    // both token programs.
    const FROZEN: u32 = 17;
    let (mut refused, mut given) = (0, 0);
    for name in ["meteora-damm-v2-only-b", "meteora-damm-v2-compounding"] {
        let (_, case, fresh) = recorded(name).remove(0);
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (vault, mint) in [
            (on_chain.token_a_vault, on_chain.token_a_mint),
            (on_chain.token_b_vault, on_chain.token_b_mint),
        ] {
            let mut frozen = fresh.clone();
            // The mint's freeze authority, an optional key at byte 46.
            let mut issued = frozen.account(&mint).unwrap();
            if issued.data[46..50] == [0; 4] {
                issued.data[46..50].copy_from_slice(&[1, 0, 0, 0]);
                issued.data[50..82].copy_from_slice(&[9; 32]);
                frozen.svm.set_account(mint, issued).unwrap();
                given += 1;
            }
            let mut account = frozen.account(&vault).unwrap();
            account.data[108] = 2;
            let program = account.owner;
            frozen.svm.set_account(vault, account).unwrap();
            for input in [pair.quote.mint, pair.base.mint] {
                let what = format!("{name}: {vault} frozen: {input}");
                let (amount, _) = priced(&fresh, &*pool, &input).unwrap();
                let quoted = quote(
                    &frozen,
                    &*open(&frozen, &case),
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                );
                assert!(quoted.is_ok(), "{what}: {quoted:?}");
                let mut bench = frozen.clone();
                let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                let why = swap(&mut bench, &*pool, &req)
                    .unwrap()
                    .outcome
                    .err()
                    .unwrap_or_else(|| panic!("{what}: the program ran it"));
                assert!(is_the_venues(&why, &program, FROZEN), "{what}: {why}");
                refused += 1;
            }
        }
    }
    assert_eq!(
        (refused, given),
        (8, 3),
        "refused, mints given a freeze authority"
    );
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

/// Whether `mint` carries an extension of `kind`.
fn carries(bench: &Bench, mint: &Address, kind: u16) -> bool {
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
}

/// Writes `what` of [`WRITTEN`] on `mint`. `false` where the mint
/// already carries what it would add: a fee, a pause, a hook, a delegate.
fn write_on(bench: &mut Bench, case: &Case, mint: &Address, what: &str) -> bool {
    let epoch = bench.clock().epoch;
    let others = |bench: &mut Bench, n: usize| {
        for (kind, len) in &OTHERS[..n] {
            extend(bench, case, mint, *kind, &vec![0; *len]);
        }
    };
    let adds: &[u16] = match what {
        "a permanent delegate" => &[12],
        "a pause, off" => &[26],
        "a hook with no program" => &[14],
        "what real mints carry, six more" => &[3, 12, 4, 25, 26, 6],
        _ if what.starts_with("a fee") => &[1],
        _ => &[],
    };
    if adds.iter().any(|kind| carries(bench, mint, *kind)) {
        return false;
    }
    match what {
        "one extension more" => others(bench, 1),
        "three more" => others(bench, 3),
        "six more" => others(bench, 6),
        "three more, before its own" => prepend(bench, mint, &OTHERS[..3]),
        "a permanent delegate" => extend(bench, case, mint, 12, &[0; 32]),
        "a pause, off" => extend(bench, case, mint, 26, &[0; 33]),
        "a hook with no program" => extend(bench, case, mint, 14, &[0; 64]),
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

/// **A swap of `amount` of `input`, with the input pinned, or with the
/// output pinned at what that swap pays**, held to what a swap is held
/// to: what its leg declared, and what its swap burnt. `None` where the
/// module prices no such swap.
fn declared_and_burnt(
    what: &str,
    case: &Case,
    before: &Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Option<(u32, u64)> {
    let pool = open(before, case);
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
    let mut bench = before.clone();
    let req = request(&bench, &*pool, input, amounts.0, amounts.1, mode);
    let ran = swap(&mut bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    holds(&bench, case, &*pool, &req, &ran, amounts).unwrap_or_else(|why| panic!("{what}: {why}"));
    Some((ran.leg.compute_units, ran.leg_units()))
}

/// [`declared_and_burnt`], and how far under the numbers of their mints
/// the swap's transfers burnt, together: what the leg declares over its
/// swap for the transfers alone, the program's own part apart.
fn declared_burnt_and_transfers_under(
    what: &str,
    case: &Case,
    before: &Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Option<(u32, u64, u64)> {
    declared_and_burnt_at(what, case, before, input, amount, mode, false)
}

/// **What the trader's two accounts at their costliest are declared at
/// by a leg on `pair`** that takes `input`: the transfer from the
/// trader's, the call that clears its delegate, and the one to the
/// recipient's ([`compute::own_units`]), and what the program reads more
/// of the two ([`compute::OWN_READ_UNITS`]).
fn wallets_declared(bench: &Bench, pair: &dad_venue::Pair, input: &Address) -> u32 {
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

/// [`declared_burnt_and_transfers_under`], and where `costliest` is set
/// the trader's two accounts are made and left at their costliest before
/// the swap ([`Bench::costliest_own`]), the one it takes from allowed
/// exactly what it takes: the swap is held to all a swap is held to but
/// its transfers' numbers, which such accounts make it burn past, and
/// how far its transfers came under is not counted.
#[allow(clippy::too_many_arguments)]
fn declared_and_burnt_at(
    what: &str,
    case: &Case,
    before: &Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
    costliest: bool,
) -> Option<(u32, u64, u64)> {
    let pool = open(before, case);
    let pair = pool.pair();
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
    let mut bench = before.clone();
    let req = request(&bench, &*pool, input, amounts.0, amounts.1, mode);
    if costliest {
        let side = pair.side(input).unwrap();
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
            .costliest_own(&leg, amounts.0)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
    }
    let ran = swap(&mut bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    if costliest {
        proof::holds(&bench, case, &*pool, &req, &ran, amounts)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        return Some((ran.leg.compute_units, ran.leg_units(), 0));
    }
    holds(&bench, case, &*pool, &req, &ran, amounts).unwrap_or_else(|why| panic!("{what}: {why}"));
    let number = |mint: &Address| {
        let side = pair.side(mint).unwrap();
        u64::from(
            compute::transfer_units(
                mint,
                &before.account(mint).unwrap().data,
                &side.token_program,
            )
            .unwrap(),
        )
    };
    let under = ran
        .outcome
        .token_calls()
        .iter()
        .zip([req.input, req.output])
        .map(|((_, burnt), mint)| number(&mint) - burnt)
        .sum();
    Some((ran.leg.compute_units, ran.leg_units(), under))
}

/// **A leg declares what its swap burns, by the mints it moves.** Under
/// Token-2022 a transfer burns by the extensions its mint carries, and
/// the program itself looks through each such mint for a transfer fee at
/// every swap: a leg counts both from the two mints, as the pool read
/// them when it was opened.
///
/// On every recorded pool with a mint under Token-2022, that mint is
/// written with more than it carries: extensions a transfer does not look
/// for, after its own and before them; each of the four it looks for,
/// saying nothing that stops a swap; the six that real mints carry; a fee
/// neither schedule of which takes anything, one capped at nothing and
/// one that starts five epochs on, where the mint has none; and bytes
/// after the last extension, two, eight and five thousand, and to a
/// length that is a multiple of 250 and to one byte short of it. On each
/// state a swap each way at three sizes, with the input pinned and with
/// the output pinned: every swap is held to what a swap is held to, its
/// leg declares no less than it burnt, and each transfer burnt no more
/// than its mint's number.
///
/// And the same swap on the pool as it is. What a mint is written with
/// moves no amount but where a fee takes some, so the two swaps differ by
/// the mint alone: a swap burns over the same swap of the pool as it is
/// what its leg declares over that swap's, to the unit, wherever what was
/// written obliges nothing of the token accounts and is no fee. Elsewhere
/// it is pinned, state by state, how far the two differ: a fee is
/// declared at the most its computing burns; two bytes after the last
/// extension end the program's look sooner than four; and an entry the
/// mint obliges its accounts to carry costs the transfer more or less
/// than on an associated account, by what the pool's vault carried.
#[test]
fn a_leg_declares_what_its_swap_burns_by_its_mints() {
    use std::collections::{BTreeMap, BTreeSet};
    const SIZES: [u64; 3] = [1_000_000, 1_000_000_000, 50_000_000_000];
    let (mut pools, mut states, mut swaps, mut to_the_unit) = (0u32, 0u32, 0u32, 0u32);
    // By what was written: how much more or less each swap came under
    // its number than the same swap on the pool as it is, where not the
    // same.
    let mut apart: BTreeMap<&str, BTreeSet<i64>> = BTreeMap::new();
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let heavy: Vec<Address> = [pair.base, pair.quote]
            .iter()
            .filter(|side| side.token_program == TOKEN_2022_PROGRAM)
            .map(|side| side.mint)
            .collect();
        if heavy.is_empty() {
            continue;
        }
        pools += 1;
        for mint in &heavy {
            for what in WRITTEN {
                let mut bench = fresh.clone();
                if !write_on(&mut bench, &case, mint, what) {
                    continue;
                }
                states += 1;
                for input in [pair.base.mint, pair.quote.mint] {
                    for size in SIZES {
                        for mode in [Mode::ExactIn, Mode::ExactOut] {
                            let on =
                                format!("{name}: {what} on {mint}: {size} of {input}, {mode:?}");
                            let plain = declared_and_burnt(&on, &case, &fresh, &input, size, mode);
                            let written =
                                declared_and_burnt(&on, &case, &bench, &input, size, mode);
                            let (Some(plain), Some(written)) = (plain, written) else {
                                assert_eq!(
                                    (plain.is_some(), written.is_some()),
                                    (false, false),
                                    "{on}: priced on one and not the other"
                                );
                                continue;
                            };
                            swaps += 1;
                            let under =
                                |(declared, burnt): (u32, u64)| i64::from(declared) - burnt as i64;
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
        }
    }
    println!("{pools} pools, {states} states, {swaps} swaps, {to_the_unit} to the unit");
    for (what, more) in &apart {
        println!("{what}: {more:?}");
    }
    assert_eq!((pools, states, swaps, to_the_unit), (4, 58, 696, 408));
    let apart: Vec<(&str, Vec<i64>)> = apart
        .into_iter()
        .map(|(what, more)| (what, more.into_iter().collect()))
        .collect();
    // A fee, declared at the most its computing burns: one that takes
    // nothing at 245 units, 215 where the swap pins its input; one that
    // names a rate at 972. An entry the mint obliges its accounts to
    // carry, the fee's, the pause's, the hook's: on a vault of no
    // extension it makes the transfer 12 units dearer than on an
    // associated account, on one that carries the fee's already 54
    // cheaper. Two bytes after the last extension: the program's look
    // stops on them 11 units sooner than on four. An extension that lets
    // the mint's accounts take a confidential state or confidential fees:
    // the leg declares the trader's account of the mint 125 units dearer
    // for each (the six more, two such; what real mints carry, one), which
    // as made burns nothing more.
    assert_eq!(
        apart,
        [
            ("a fee capped at nothing", vec![183, 208, 714]),
            ("a fee from five epochs on", vec![1_103, 1_133]),
            ("a fee that takes nothing", vec![-12, 18]),
            ("a hook with no program", vec![-12, 54]),
            ("a pause, off", vec![-12, 54]),
            ("six more", vec![250]),
            ("two bytes after its extensions", vec![11]),
            ("what real mints carry, six more", vec![113, 179]),
        ]
    );
}

/// The values a number of the grid takes: a power of two well inside
/// what a balance holds, a larger one, and the most a vault can hold of
/// the token, under 2^59 lamports for SOL.
fn grid_of(most: u64) -> [u64; 3] {
    [1 << 20, 1 << 40, most]
}

/// **The states of the search at the largest numbers**, written for a
/// recorded pool, each with its label: what
/// [`a_leg_declares_what_its_swap_burns_at_the_largest_numbers`] runs.
fn the_largest_states(name: &str, case: &Case, fresh: &Bench) -> Vec<(String, Bench)> {
    use dad_venue_meteora_damm_v2::price::{delta_a, delta_b};
    let key = pool_of(case);
    let on_chain = state(fresh, &key);
    let compounding =
        CollectFeeMode::of(on_chain.collect_fee_mode) == Some(CollectFeeMode::Compounding);
    let dynamic = on_chain.dynamic_fee.is_some();
    let (vault_a, vault_b) = (on_chain.token_a_vault, on_chain.token_b_vault);
    // What each vault holds beyond what the pool tracks.
    let beyond_a = balance(fresh, &vault_a).saturating_sub(on_chain.token_a_amount);
    let beyond_b = balance(fresh, &vault_b).saturating_sub(on_chain.token_b_amount);
    let most = |vault: &Address| {
        let native = fresh.account(vault).unwrap().data[109..113] == [1, 0, 0, 0];
        if native {
            1u64 << 59
        } else {
            u64::MAX / 2
        }
    };
    let (most_a, most_b) = (most(&vault_a), most(&vault_b));
    let tracking = |bench: &mut Bench, a: u64, b: u64| {
        write(bench, &key, TRACKED_A_AT, &a.to_le_bytes());
        write(bench, &key, TRACKED_B_AT, &b.to_le_bytes());
        for (vault, amount) in [(vault_a, a + beyond_a), (vault_b, b + beyond_b)] {
            let mut account = bench.account(&vault).unwrap();
            let held = u64::from_le_bytes(account.data[64..72].try_into().unwrap());
            account.data[64..72].copy_from_slice(&amount.to_le_bytes());
            if account.data[109..113] == [1, 0, 0, 0] {
                account.lamports = account.lamports - held + amount;
            }
            bench.svm.set_account(vault, account).unwrap();
        }
    };
    let mut states: Vec<(String, Bench)> = vec![("as recorded".into(), fresh.clone())];
    let mut later = fresh.clone();
    later.advance(40 * 86_400);
    states.push(("forty days on".into(), later));
    if compounding {
        for a in grid_of(most_a) {
            for b in grid_of(most_b) {
                let mut bench = fresh.clone();
                tracking(&mut bench, a, b);
                states.push((format!("tracking {a} and {b}"), bench));
            }
        }
    } else {
        let (min, max) = (on_chain.sqrt_min_price, on_chain.sqrt_max_price);
        let (low, high) = ((min as f64).ln(), (max as f64).ln());
        for at in [0.02f64, 0.5, 0.98] {
            let price = (low + (high - low) * at).exp() as u128;
            let fits = |liquidity: u128| {
                matches!(
                    (
                        delta_a(price, max, liquidity, true),
                        delta_b(min, price, liquidity, true)
                    ),
                    (Some(a), Some(b)) if a <= most_a && b <= most_b
                )
            };
            // The most liquidity whose amounts a balance holds.
            let (mut fitting, mut past) = (1u128, u128::MAX);
            assert!(fits(fitting), "{name}: {at}");
            while fitting < past {
                let mid = fitting + (past - fitting).div_ceil(2);
                if fits(mid) {
                    fitting = mid
                } else {
                    past = mid - 1
                }
            }
            for (liquidity, how) in [
                (fitting, "the most liquidity"),
                (fitting >> 24, "a 2^24th of the most liquidity"),
            ] {
                let a = delta_a(price, max, liquidity, true).unwrap();
                let b = delta_b(min, price, liquidity, true).unwrap();
                let mut bench = fresh.clone();
                write(&mut bench, &key, 360, &liquidity.to_le_bytes());
                write(&mut bench, &key, SQRT_PRICE_AT, &price.to_le_bytes());
                tracking(&mut bench, a, b);
                states.push((format!("at {at} of its range, {how}"), bench));
            }
        }
    }
    if dynamic {
        let at_most: Vec<(String, Bench)> = states
            .iter()
            .map(|(label, bench)| {
                let mut bench = bench.clone();
                let d = bench.account(&key).unwrap().data;
                let most = u128::from(u32::from_le_bytes(d[64..68].try_into().unwrap()));
                let now = bench.clock().unix_timestamp as u64;
                write(&mut bench, &key, 136, &most.to_le_bytes());
                write(&mut bench, &key, LAST_UPDATE_AT, &now.to_le_bytes());
                (format!("{label}, its reference at its most"), bench)
            })
            .collect();
        states.extend(at_most);
    }
    // A schedule that steps down by a power, its exponent at twelve bits
    // that are one: 4,095 periods, a reduction of one basis point, the
    // schedule over. The program's power takes one product for each bit
    // that is one.
    let exponential = matches!(
        BaseFeeMode::of(on_chain.base_fee.mode),
        Some(BaseFeeMode::TimeExponential | BaseFeeMode::PriceExponential)
    );
    if exponential {
        let over: Vec<(String, Bench)> = states
            .iter()
            .map(|(label, bench)| {
                let mut bench = bench.clone();
                periods_over(&mut bench, &key, 4_095);
                (format!("{label}, its periods at 4,095"), bench)
            })
            .collect();
        states.extend(over);
    }
    if !compounding {
        let first: Vec<(String, Bench)> = states
            .iter()
            .map(|(label, bench)| {
                let mut bench = bench.clone();
                write(&mut bench, &key, 696, &[0]);
                write(&mut bench, &key, TRACKED_A_AT, &[0; 16]);
                (format!("{label}, of the first layout"), bench)
            })
            .collect();
        states.extend(first);
    }
    states
}

/// **Writes a schedule that steps down by a power past its end**: its
/// periods at `periods`, which is the exponent the program's power takes
/// once the schedule is over, and a reduction of one basis point; in time
/// or in slots a period of one, the pool opened 70,000 of them before the
/// clock; in price, the window over.
fn periods_over(bench: &mut Bench, key: &Address, periods: u16) {
    let on_chain = state(bench, key);
    write(bench, key, 22, &periods.to_le_bytes());
    write(bench, key, 32, &1u64.to_le_bytes());
    match BaseFeeMode::of(on_chain.base_fee.mode) {
        Some(BaseFeeMode::TimeExponential) => {
            write(bench, key, 24, &1u64.to_le_bytes());
            let clock = bench.clock();
            let now = if on_chain.activation_type == 0 {
                clock.slot
            } else {
                clock.unix_timestamp as u64
            };
            write(bench, key, 472, &(now - 70_000).to_le_bytes());
        }
        Some(BaseFeeMode::PriceExponential) => {
            let step = u64::from(on_chain.base_fee.second_factor as u32);
            write(bench, key, 24, &step.to_le_bytes());
        }
        other => panic!("not a schedule by a power: {other:?}"),
    }
}

/// **A leg declares what its swap burns at the largest numbers a chain
/// can hold**: the search the module's own numbers were set by, run
/// again. On every recorded pool, each of these written for it: a pool of
/// one position at a price a fiftieth, a half and forty-nine fiftieths of
/// its range from its lowest, at the most liquidity whose amounts a
/// balance holds there (2^59 lamports for SOL) and at a 2^24th of it,
/// tracking those amounts and its vaults holding them with what they hold
/// beyond; a constant product tracking 2^20, 2^40 or the most of each
/// token; the pool as it is with the clock forty days on; each with a
/// dynamic fee's reference at its most where the pool has one, each with
/// the periods of a schedule that steps down by a power at 4,095 where
/// the pool has one, and each written back to the first layout where it
/// is not compounding. On each
/// state, a swap each way at the three largest of a thousand SOL, 2^40,
/// 2^48, 2^52, 2^56, 2^59, 2^62 and half the most a balance holds that
/// the module prices, with the input pinned and with the output pinned:
/// every swap is held to what a swap is held to, and its leg declares no
/// less than it burnt. By layout and by what the pool is, the closest a
/// swap came to its number is pinned: the hundred units the module's
/// numbers have over the most this search found, where the search that
/// set them found it at these sizes.
#[test]
fn a_leg_declares_what_its_swap_burns_at_the_largest_numbers() {
    use std::collections::BTreeMap;
    const SIZES: [u64; 8] = [
        1_000_000_000_000,
        1 << 40,
        1 << 48,
        1 << 52,
        1 << 56,
        1 << 59,
        1 << 62,
        u64::MAX / 2,
    ];
    let mut swaps = 0u32;
    // By layout, a dynamic fee and compounding: the least a swap came
    // under its number.
    let mut closest: BTreeMap<(&'static str, bool, bool), u64> = BTreeMap::new();
    // Where each closest is.
    let mut at: BTreeMap<(&'static str, bool, bool), String> = BTreeMap::new();
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let on_chain = state(&fresh, &key);
        let compounding =
            CollectFeeMode::of(on_chain.collect_fee_mode) == Some(CollectFeeMode::Compounding);
        let dynamic = on_chain.dynamic_fee.is_some();
        let states = the_largest_states(&name, &case, &fresh);
        for (label, before) in &states {
            let pool = open(before, &case);
            let pair = pool.pair();
            let layout = if before.account(&key).unwrap().data[696] == 0 {
                "the first layout"
            } else {
                "as recorded"
            };
            for input in [pair.base.mint, pair.quote.mint] {
                let priced: Vec<u64> = SIZES
                    .into_iter()
                    .filter(|size| {
                        quote(before, &*pool, &input, *size, Mode::ExactIn, Walk::WIDEST).is_ok()
                    })
                    .collect();
                for size in priced.iter().rev().take(3) {
                    for mode in [Mode::ExactIn, Mode::ExactOut] {
                        let what = format!("{name}, {label}: {size} of {input}, {mode:?}");
                        let Some((declared, burnt)) =
                            declared_and_burnt(&what, &case, before, &input, *size, mode)
                        else {
                            continue;
                        };
                        swaps += 1;
                        let under = u64::from(declared) - burnt;
                        let entry = closest
                            .entry((layout, dynamic, compounding))
                            .or_insert(u64::MAX);
                        if under < *entry {
                            *entry = under;
                            at.insert((layout, dynamic, compounding), what);
                        }
                    }
                }
            }
        }
    }
    println!("{swaps} swaps; the closest by layout, a dynamic fee and compounding: {closest:?}");
    for (kind, what) in &at {
        println!("{kind:?}: {what}");
    }
    assert_eq!(swaps, 3_612);
    // A hundred units under its number, and the 65 its leg declares for
    // the trader's two accounts of mints under SPL Token at their
    // costliest, which as made burn nothing more, on every kind but a
    // pool with neither a dynamic fee nor compounding, whose number a
    // swap of 2^60 set, a size this grid does not run: that swap is held
    // apart (`the_swap_that_set_each_number_comes_a_hundred_under_it`).
    assert_eq!(
        closest.into_iter().collect::<Vec<_>>(),
        [
            (("as recorded", false, false), 210),
            (("as recorded", false, true), 165),
            (("as recorded", true, false), 165),
            (("as recorded", true, true), 165),
            (("the first layout", false, false), 213),
            (("the first layout", true, false), 165),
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
/// bytes too**: the program's look through a mint of no extension, and
/// through one with bytes for extensions before it goes past any. On
/// every recorded pool, the mint of the token program that is not wrapped
/// SOL is written as a mint of Token-2022, with its accounts: of no
/// extension, with room for extensions and none, with one extension that
/// a transfer does not look for, and with bytes after it. On each, a swap
/// each way with the input pinned and with the output pinned, held to
/// what a swap is held to, and set beside the same swap on the pool as it
/// is: by what the mint is written as, how much more or less it comes
/// under its number is pinned. The pool's vaults, of no extension, make
/// each transfer cheaper than between associated accounts.
#[test]
fn a_mint_moved_to_token_2022_is_declared_by_its_bytes() {
    use std::collections::{BTreeMap, BTreeSet};
    let mut swaps = 0u32;
    let mut apart: BTreeMap<&str, BTreeSet<i64>> = BTreeMap::new();
    for (name, case, fresh) in recorded(CASES) {
        let pair = open(&fresh, &case).pair();
        let Some(moved) = [pair.base, pair.quote]
            .into_iter()
            .find(|side| side.token_program == TOKEN_PROGRAM && side.mint != WRAPPED_SOL_MINT)
        else {
            continue;
        };
        let mint = moved.mint;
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
                    let size = 1_000_000_000;
                    let plain = declared_and_burnt(&on, &case, &fresh, &input, size, mode);
                    let written = declared_and_burnt(&on, &case, &bench, &input, size, mode);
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
    assert_eq!(swaps, 240);
    let apart: Vec<(&str, Vec<i64>)> = apart
        .into_iter()
        .map(|(what, more)| (what, more.into_iter().collect()))
        .collect();
    // A transfer under Token-2022 from or to a vault of no extension
    // burns 120 units under its mint's number; the look through a mint
    // with room for extensions and none 3 under its 113; and two bytes
    // after the last extension end it 11 sooner than four. And the leg
    // declares the trader's account of the mint at its costliest, which
    // as made burns nothing more: 269 units more to it under Token-2022,
    // 327 more from it (334, against 7 under SPL Token).
    assert_eq!(
        apart,
        [
            ("of no extension", vec![389, 447]),
            ("with one extension", vec![389, 447]),
            (
                "with one extension and eight bytes after it",
                vec![389, 447]
            ),
            ("with one extension and two bytes after it", vec![400, 458]),
            ("with room for extensions and none", vec![392, 450]),
        ]
    );
}

/// **The swap that set each of the module's own numbers comes a hundred
/// units under it.** Each number is the most a swap of its kind burnt in
/// the search at the largest numbers, its transfers and its looks taken
/// off, and a hundred units; here is the state and the swap that set it,
/// each run again, and held to coming under its leg by those hundred
/// units and by what its transfers burn under their mints' numbers, to
/// the unit. A pool with neither a dynamic fee nor compounding: the
/// schedule in price whose mint is under Token-2022, at a half of its
/// range and the most liquidity, 2^60 of SOL in, the output pinned at
/// what that pays. With a dynamic fee: the schedule that steps down by a
/// power in time, its exponent at 4,095 periods, at a half of its range
/// and a 2^24th of the most liquidity; the same of the first layout,
/// which sets the first layout's number. Compounding, and with both: the
/// constant products of 2^40 and 2^20, and of 2^20 and 2^40, 2^62 in.
///
/// The hundred is past what the leg declares for the trader's two
/// accounts at their costliest, which as the token programs make them
/// burn nothing more. Each swap is then sent again with the accounts at
/// their costliest ([`Bench::costliest_own`], the one it takes from
/// allowed exactly what it takes), and how far under its leg it burnt is
/// pinned: some hundreds of units nearer on the schedule in price, whose
/// mint under Token-2022 is the recipient's; without the count of the
/// accounts it is past.
#[test]
fn the_swap_that_set_each_number_comes_a_hundred_under_it() {
    let half = "at 0.5 of its range";
    let mut found = Vec::new();
    for (kind, case_name, label, size, mode) in [
        (
            "neither",
            "price-schedule-both-token",
            format!("{half}, the most liquidity"),
            1u64 << 60,
            Mode::ExactOut,
        ),
        (
            "a dynamic fee",
            "schedule-exponential-time",
            format!("{half}, a 2^24th of the most liquidity, its periods at 4,095"),
            0,
            Mode::ExactOut,
        ),
        (
            "a dynamic fee, the first layout",
            "schedule-exponential-time",
            format!(
                "{half}, a 2^24th of the most liquidity, its periods at 4,095, of the first layout"
            ),
            0,
            Mode::ExactOut,
        ),
        (
            "compounding",
            "compounding-price-schedule",
            "tracking 1099511627776 and 1048576".to_string(),
            1 << 62,
            Mode::ExactIn,
        ),
        (
            "both",
            "compounding-dynamic",
            "tracking 1048576 and 1099511627776".to_string(),
            1 << 62,
            Mode::ExactIn,
        ),
    ] {
        let (name, case, fresh) = recorded(&format!("{CASES}{case_name}")).remove(0);
        let (_, before) = the_largest_states(&name, &case, &fresh)
            .into_iter()
            .find(|(written, _)| *written == label)
            .unwrap_or_else(|| panic!("{name}: no state {label}"));
        let pair = open(&before, &case).pair();
        // The size of the swap, where it is not given: each of the
        // proof's, both ways, the closest kept.
        let sizes: Vec<u64> = if size == 0 {
            vec![1 << 59, 1 << 62, u64::MAX / 2]
        } else {
            vec![size]
        };
        let mut closest: Option<(i64, u32, u64, u64, u64, bool)> = None;
        for input in [pair.base.mint, pair.quote.mint] {
            for size in &sizes {
                let what = format!("{name}, {label}: {size} of {input}, {mode:?}");
                let Some((declared, burnt, transfers)) =
                    declared_burnt_and_transfers_under(&what, &case, &before, &input, *size, mode)
                else {
                    continue;
                };
                // Past what the leg declares for the trader's accounts
                // at their costliest, which as made burn nothing more.
                let wallets = wallets_declared(&before, &pair, &input);
                let own =
                    i64::from(declared) - i64::from(wallets) - burnt as i64 - transfers as i64;
                if closest.is_none_or(|(least, ..)| own < least) {
                    closest = Some((
                        own,
                        declared,
                        burnt,
                        transfers,
                        *size,
                        input == pair.base.mint,
                    ));
                }
            }
        }
        let closest = closest.unwrap_or_else(|| panic!("{name}: no swap"));
        // The same swap with the trader's accounts at their costliest:
        // how far under its leg it burnt.
        let (size, a_in) = (closest.4, closest.5);
        let input = if a_in {
            pair.base.mint
        } else {
            pair.quote.mint
        };
        let what = format!("{name}, {label}: {size} of {input}, {mode:?}, at the costliest");
        let (declared, burnt, _) =
            declared_and_burnt_at(&what, &case, &before, &input, size, mode, true).unwrap();
        let costliest = i64::from(declared) - burnt as i64;
        println!("{kind}: {name}, {label}: {closest:?}, at the costliest {costliest}");
        found.push((kind, closest, costliest));
    }
    // By kind: how far the swap's own part came under its number, its
    // leg's number, what it burnt, how far its transfers came under
    // their mints', its size and whether token a went in.
    let most = u64::MAX / 2;
    assert_eq!(
        found,
        [
            ("neither", (100, 19_795, 19_241, 120, 1 << 60, false), 276),
            ("a dynamic fee", (100, 21_458, 21_293, 0, most, false), 158),
            (
                "a dynamic fee, the first layout",
                (100, 25_891, 25_726, 0, most, false),
                158
            ),
            ("compounding", (100, 32_131, 31_966, 0, 1 << 62, false), 158),
            ("both", (100, 32_178, 32_013, 0, 1 << 62, false), 158),
        ]
    );
}
