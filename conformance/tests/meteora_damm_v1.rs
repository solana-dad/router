//! **The Meteora DAMM v1 module against the pools' program and the vault
//! program.**
//!
//! Every recorded pool (a constant product of SOL and USDC, two stable
//! pools of dollars, a stable pool of SOL and each of two liquid-staking
//! tokens at the price it caches, the pool a launch curve migrated into,
//! a thin pool) is opened by the module from the bench's accounts. The
//! module quotes, builds, and the two programs run what it built with a
//! slippage of zero: a quote one atom above what the program pays fails
//! the comparison, one atom below fails it too.
//!
//! A depeg pool's cached price had expired at the slot of every recorded
//! one: the bench's clock is set to a moment the cache is in date for
//! ([`ready`]), and the cache's own expiry is held apart.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    burns_what_is_declared, holds, is_an_error_of, is_the_venues, moves_what_the_leg_says, names,
    quote, recorded, request, swap, swap_alone, trades_by_its_bytes, unaccounted, venue_refuses,
    with_input, Ran,
};
use dad_conformance::spot::beats;
use dad_conformance::{Bench, Case};
use dad_token::address::TOKEN_PROGRAM;
use dad_tx::budget::COMPUTE_UNITS_MOST;
use dad_venue::{check, Address, Candidate, LegReq, Mode, Pool, Query, Refusal, Role, Venue, Walk};
use dad_venue_meteora_damm_v1::accounts::{Curve, DepegKind, PoolState, Vault};
use dad_venue_meteora_damm_v1::price::{Swap, BASE_CACHE_EXPIRES};
use dad_venue_meteora_damm_v1::{program, trade, written_minimum, DammV1Pool, MODULE};

const CASES: &str = "meteora-damm-v1-";

/// The slot of the build the chain ran before the cases' (`ea4e6581…`).
/// Both answered the same transactions the same, to the atom.
const BUILD_BEFORE: u64 = 468_782_174;

/// The pools' program's own errors, by their numbers and the words its
/// log gives them: a swap that releases less than its minimum ("Exceeded
/// slippage tolerance"), a pool that is disabled or not open yet ("Pool
/// disabled"), an activation of a kind it does not have ("Invalid
/// activation type"), its arithmetic stopped ("Math operation
/// overflow"), and a depeg pool whose cached price has expired without
/// the stake pool's account ("Invalid remaining accounts length").
const EXCEEDED_SLIPPAGE: u32 = 6_004;
const POOL_DISABLED: u32 = 6_015;
const INVALID_ACTIVATION_TYPE: u32 = 6_048;
const MATH_OVERFLOW: u32 = 6_000;
const EXPIRED_CACHE: u32 = 6_027;
/// And a swap its curve has no answer for ("Given pool token amount
/// results in zero trading tokens").
const ZERO_TRADING_TOKENS: u32 = 6_006;
/// The vault program's: a deposit into a vault that is disabled ("Vault
/// is disabled").
const VAULT_DISABLED: u32 = 6_000;
/// Anchor's, for an account the program writes named read-only.
const CONSTRAINT_MUT: u32 = 2_000;
/// The token program's: a balance short of a transfer, a frozen account.
const INSUFFICIENT_FUNDS: u32 = 1;
const ACCOUNT_FROZEN: u32 = 17;

/// The first eight bytes of the pools' program's swap event:
/// `sha256("event:Swap")`.
const SWAP_EVENT: [u8; 8] = [0x51, 0x6c, 0xe3, 0xbe, 0xcd, 0xd0, 0x0a, 0xc4];

/// A wallet that is not the bench's trader: the last of the bench's own,
/// whose token accounts the cases account for as they do the trader's.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 7] = [
    1,
    1_000,
    100_000,
    10_000_000,
    1_000_000_000,
    100_000_000_000,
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

fn typed(bench: &Bench, key: &Address) -> DammV1Pool {
    DammV1Pool::at(*key, None, &bench.chain()).unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

fn state(bench: &Bench, key: &Address) -> PoolState {
    PoolState::decode(&bench.account(key).unwrap().data).unwrap()
}

fn vault(bench: &Bench, key: &Address) -> Vault {
    Vault::decode(&bench.account(key).unwrap().data).unwrap()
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

/// Sets the bench's clock to `unix_timestamp`, its slot where it is.
fn set_time(bench: &mut Bench, unix_timestamp: i64) {
    let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
    clock.unix_timestamp = unix_timestamp;
    bench.svm.set_sysvar(&clock);
}

/// When a depeg pool cached its price, where the pool is one.
fn depeg_cache(bench: &Bench, key: &Address) -> Option<u64> {
    match state(bench, key).curve {
        Curve::Stable(stable) if stable.depeg.kind != DepegKind::None => {
            Some(stable.depeg.base_cache_updated)
        }
        _ => None,
    }
}

/// **The case on a bench that trades**: as recorded, but for a depeg
/// pool, whose cached price had expired at the slot of every recorded
/// one: there the clock is a hundred seconds after the cache.
fn ready(case: &Case, fresh: &Bench) -> Bench {
    let mut bench = fresh.clone();
    if let Some(cached) = depeg_cache(fresh, &pool_of(case)) {
        set_time(&mut bench, cached as i64 + 100);
    }
    bench
}

/// An exact-in query of `amount` of `input`.
fn query<'a>(
    input: &Address,
    amount: u64,
    chain: &'a dyn dad_venue::Accounts,
    clock: &'a dad_venue::Clock,
) -> Query<'a> {
    Query {
        accounts: chain,
        clock,
        input: *input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    }
}

/// The swap the module prices, whole.
fn priced_whole(
    bench: &Bench,
    key: &Address,
    input: &Address,
    amount: u64,
) -> Result<Swap, Refusal> {
    let chain = bench.chain();
    let clock = bench.clock();
    typed(bench, key).swap(&query(input, amount, &chain, &clock))
}

/// **What the pools' program says of a swap**, from the event it logs:
/// what came in, what the pool's reserve of the output released, the
/// pool's part of the fee, the protocol's part, and a host's. The first
/// is not held here.
fn swap_event(logs: &[String]) -> [u64; 5] {
    let mut events = logs
        .iter()
        .filter_map(|line| line.strip_prefix("Program data: "))
        .filter_map(dad_conformance::rpc::unbase64)
        .filter(|data| data.starts_with(&SWAP_EVENT));
    let data = events.next().expect("no swap event in the logs");
    assert!(events.next().is_none(), "two swaps in one transaction");
    assert_eq!(data.len(), 48);
    let word = |n: usize| u64::from_le_bytes(data[8 + 8 * n..16 + 8 * n].try_into().unwrap());
    [word(0), word(1), word(2), word(3), word(4)]
}

/// What a swap did, held to its quote and to what every swap is held to.
struct Done {
    received: u64,
    units: u64,
    /// Whether the pool's reserve released one atom more than the trader
    /// received.
    released_more: bool,
}

/// **A swap asked an atom under the module's quote, held to it**: the
/// destination receives the quote to the atom and the source loses the
/// amount. An atom under the quote is the least slippage at which every
/// swap runs: the leg writes a minimum above zero one atom higher
/// ([`written_minimum`]), as the program holds it against what the pool's
/// reserve of the output released, the module's [`Swap::released`], the
/// quote or one atom more. Asked one atom more than it pays, the program
/// refuses the swap with its own error. The fee the quote states is the pool's
/// part and the protocol's part of it the program logs, the protocol's
/// part is what its account received, and what the event says the
/// reserve released is the module's. The leg declares no less than its instruction burnt, and
/// everything a swap is held to holds. `req_of` makes the request the
/// proof asks for of the one at the quote.
#[allow(clippy::too_many_arguments)]
fn held(
    what: &str,
    case: &Case,
    bench: &mut Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    req_of: &dyn Fn(LegReq) -> LegReq,
    alone: bool,
) -> Done {
    let key = pool.key();
    let quoted = quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    assert_eq!(quoted.fee_mint, *input, "{what}");
    let whole = priced_whole(bench, &key, input, amount).unwrap();
    assert_eq!(
        (whole.output, whole.trade_fee),
        (quoted.amount, quoted.fee_amount),
        "{what}"
    );
    let req = req_of(request(
        bench,
        pool,
        input,
        amount,
        quoted.amount - 1,
        Mode::ExactIn,
    ));
    let past = LegReq {
        amount_out: quoted.amount + 1,
        slippage_bps: 0,
        ..req
    };
    let leg = pool.leg(&past, &bench.chain(), &bench.clock()).unwrap();
    venue_refuses(bench, pool, &past, &leg, EXCEEDED_SLIPPAGE)
        .unwrap_or_else(|why| panic!("{what}: an atom past what it pays: {why}"));
    let st = state(bench, &key);
    let protocol = if *input == st.token_a_mint {
        st.protocol_token_a_fee
    } else {
        st.protocol_token_b_fee
    };
    let sent = if alone {
        swap_alone(bench, pool, &req)
    } else {
        swap(bench, pool, &req)
    };
    let ran = sent
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    let min_at = usize::from(trade::MIN_OUT_AT);
    assert_eq!(
        ran.leg.swap.data[min_at..min_at + 8],
        written_minimum(req.min_out()).to_le_bytes(),
        "{what}: the minimum is the request's, one atom higher above zero"
    );
    holds(bench, case, pool, &req, &ran, (amount, quoted.amount))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let received = ran.outcome.token_delta(&ran.leg.destination);
    let paid = -ran.outcome.token_delta(&ran.leg.source);
    assert_eq!(
        (paid, received),
        (i128::from(amount), i128::from(quoted.amount)),
        "{what}: paid and received"
    );
    let [_, released, pool_part, protocol_part, host] = swap_event(&ran.outcome.logs);
    assert_eq!(
        pool_part + protocol_part,
        quoted.fee_amount,
        "{what}: the fee"
    );
    assert_eq!(
        protocol_part, whole.protocol_fee,
        "{what}: the protocol's part"
    );
    assert_eq!(host, 0, "{what}: a host's part");
    assert_eq!(
        ran.outcome.token_delta(&protocol),
        i128::from(protocol_part),
        "{what}: what the protocol's account received"
    );
    assert_eq!(
        released, whole.released,
        "{what}: what the reserve released"
    );
    assert!(
        released == quoted.amount || released == quoted.amount + 1,
        "{what}: released {released}, received {}",
        quoted.amount
    );
    let units = ran.leg_units();
    assert!(
        u64::from(ran.leg.compute_units) >= units,
        "{what}: burnt {units} of the {} declared",
        ran.leg.compute_units
    );
    assert_eq!(ran.leg.amount_in_at, Some(trade::AMOUNT_IN_AT), "{what}");
    Done {
        received: received as u64,
        units,
        released_more: released > quoted.amount,
    }
}

/// The request as it is.
fn as_is(req: LegReq) -> LegReq {
    req
}

/// **A swap the module refuses is one the programs refuse**: the same
/// swap, built for one atom out, is sent all the same. The refusal is the
/// pools' program's, the vault program's, or the token program's they
/// call; the answer says whose.
fn refused_by_both(fresh: &Bench, pool: &dyn Pool, input: &Address, amount: u64) -> &'static str {
    let mut bench = fresh.clone();
    let req = request(&bench, pool, input, amount, 1, Mode::ExactIn);
    let sent = swap(&mut bench, pool, &req).unwrap_or_else(|d| panic!("{input} {amount}: {d}"));
    let why = sent
        .outcome
        .err()
        .unwrap_or_else(|| panic!("{input} {amount}: the module refuses and the program ran"));
    if is_an_error_of(&why, &program::PROGRAM) {
        "pools"
    } else if is_an_error_of(&why, &program::VAULT_PROGRAM) {
        "vault"
    } else if is_an_error_of(&why, &TOKEN_PROGRAM) {
        "token"
    } else {
        panic!("{input} {amount}: not a program's own refusal: {why}")
    }
}

/// The first amount of the ladder from a thousand that the pool prices
/// for `input`, and what it pays.
fn priced(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<(u64, u64)> {
    LADDER[1..].iter().find_map(|&amount| {
        quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
            .ok()
            .map(|quoted| (amount, quoted.amount))
    })
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            let reads = pool.reads(&input, Walk::WIDEST, &base.chain());
            read += reads.len();
            assert_eq!(unaccounted(&case, &base, reads), [], "{what}: read");
            for who in 0..WALLETS {
                let bench = base.as_wallet(who);
                let req = request(&bench, &*pool, &input, 1_000_000, 1, Mode::ExactIn);
                let leg = pool
                    .leg(&req, &bench.chain(), &bench.clock())
                    .unwrap_or_else(|d| panic!("{what}: {d}"));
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
    assert_eq!((read, named), (126, 2_464), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool; and where the module has no number, the
/// programs refuse the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut released_more) = (0, 0);
    let mut refused = std::collections::BTreeMap::new();
    let (mut least, mut most) = (u64::MAX, 0);
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                let what = format!("{name}: {amount} of {input}");
                match quote(&base, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(_) => {
                        let mut bench = base.clone();
                        let done = held(
                            &what, &case, &mut bench, &*pool, &input, amount, &as_is, false,
                        );
                        least = least.min(done.units);
                        most = most.max(done.units);
                        released_more += u32::from(done.released_more);
                        println!("{what}: {} out, burnt {}", done.received, done.units);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        let by = refused_by_both(&base, &*pool, &input, amount);
                        *refused.entry(by).or_insert(0) += 1;
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
        // What the descriptor says of the venue holds on a swap of each
        // side that the pool prices.
        for input in [pair.quote.mint, pair.base.mint] {
            let (amount, quoted) = priced(&base, &*pool, &input).unwrap();
            let req = request(&base, &*pool, &input, amount, quoted, Mode::ExactIn);
            check::descriptor(
                &MODULE,
                &*pool,
                &req,
                &ANOTHER,
                &base.chain(),
                &base.clock(),
            )
            .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
        }
    }
    println!("a swap burnt {least} to {most} compute units; refused {refused:?}");
    assert_eq!(
        (ran_all, released_more),
        (81, 30),
        "swaps to the atom, swaps whose reserve released an atom more than was received"
    );
    assert_eq!(
        refused.into_iter().collect::<Vec<_>>(),
        [("pools", 11), ("vault", 6)],
        "swaps refused by both, by whose error"
    );
}

/// **No swap the program runs pays under the request's minimum.** A
/// minimum of zero is the request's, and the program takes it: the swap
/// runs and pays the quote. Any other is written one atom higher
/// ([`written_minimum`]), as the program holds it against what the
/// pool's reserve released, which is what the trader receives or one
/// atom more: asked one atom more than it pays, every swap is refused,
/// those whose reserve released that atom too, which ran with a minimum
/// written as asked and paid an atom under it; asked exactly what it
/// pays, a swap runs where its reserve released one atom more and pays
/// the minimum, and is refused where it did not; asked one atom under,
/// every swap runs.
#[test]
fn no_swap_the_program_runs_pays_under_its_minimum() {
    let (mut zero, mut past, mut past_released_more) = (0, 0, 0);
    let (mut at_ran, mut at_refused, mut under) = (0, 0, 0);
    let all = |r: LegReq| LegReq {
        slippage_bps: 10_000,
        ..r
    };
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in [1_000u64, 100_000, 10_000_000, 1_000_000_000] {
                let what = format!("{name}: {amount} of {input}");
                let Ok(whole) = priced_whole(&base, &pool.key(), &input, amount) else {
                    continue;
                };
                let req = all(request(
                    &base,
                    &*pool,
                    &input,
                    amount,
                    whole.output,
                    Mode::ExactIn,
                ));
                assert_eq!(req.min_out(), 0, "{what}");
                let mut bench = base.clone();
                let done = held(
                    &what, &case, &mut bench, &*pool, &input, amount, &all, false,
                );
                assert_eq!(done.received, whole.output, "{what}");
                zero += 1;
                let asked = |least: u64| {
                    let req = request(&base, &*pool, &input, amount, least, Mode::ExactIn);
                    assert_eq!(req.min_out(), least, "{what}");
                    let mut bench = base.clone();
                    let sent = swap(&mut bench, &*pool, &req).unwrap();
                    let at = usize::from(trade::MIN_OUT_AT);
                    assert_eq!(
                        sent.leg.swap.data[at..at + 8],
                        written_minimum(least).to_le_bytes(),
                        "{what}: asked {least}"
                    );
                    match sent.outcome {
                        Ok(ran) => {
                            let received = ran.token_delta(&sent.leg.destination);
                            assert_eq!(received, i128::from(whole.output), "{what}");
                            assert!(
                                received >= i128::from(least),
                                "{what}: asked {least}, paid {received}"
                            );
                            true
                        }
                        Err(why) => {
                            assert!(
                                is_the_venues(&why, &program::PROGRAM, EXCEEDED_SLIPPAGE),
                                "{what}: asked {least}: {why}"
                            );
                            false
                        }
                    }
                };
                let released_more = whole.released > whole.output;
                assert!(!asked(whole.output + 1), "{what}: ran one atom past");
                past += 1;
                past_released_more += u32::from(released_more);
                assert_eq!(
                    asked(whole.output),
                    released_more,
                    "{what}: at what it pays"
                );
                if released_more {
                    at_ran += 1;
                } else {
                    at_refused += 1;
                }
                assert!(asked(whole.output - 1), "{what}: an atom under");
                under += 1;
            }
        }
    }
    assert_eq!(
        (zero, past, past_released_more, at_ran, at_refused, under),
        (53, 53, 19, 19, 34, 53),
        "swaps at a minimum of zero; one atom past what they pay refused, of them whose \
         reserve released one more; at what they pay run, refused; an atom under run"
    );
}

/// **A leg inside a route keeps its own minimum, and the program enforces
/// it.** The row admits no minimum the swap program would write into the
/// leg, so the swap program writes there only its input, what the hop
/// before paid, where the leg says (`Leg::amount_in_at`). On every pool,
/// each way, at the first size of the ladder paid a thousand atoms at
/// least, a leg asked an atom under its quote, its minimum written at the
/// quote: with
/// its own input it runs and pays the quote; with an input a hundredth
/// smaller written where the swap program writes it, as where the hop
/// before paid under its quote, the program refuses it for its minimum,
/// and the route reverts.
#[test]
fn a_leg_inside_a_route_keeps_its_own_minimum() {
    let (mut ran_all, mut refused) = (0, 0);
    assert!(MODULE.row().rules.is_empty(), "the row admits a minimum");
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            // The first size of the ladder paid a thousand atoms at least,
            // of which a hundredth less is paid less.
            let (amount, pays) = LADDER
                .iter()
                .find_map(|&amount| {
                    let pays = quote(&base, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .ok()?
                        .amount;
                    (pays >= 1_000).then_some((amount, pays))
                })
                .unwrap();
            let what = format!("{name}: {amount} of {input}");
            let req = request(&base, &*pool, &input, amount, pays - 1, Mode::ExactIn);
            let leg = pool.leg(&req, &base.chain(), &base.clock()).unwrap();
            let mut bench = base.clone();
            held(
                &what, &case, &mut bench, &*pool, &input, amount, &as_is, false,
            );
            ran_all += 1;
            let less = amount - (amount / 100).max(1);
            let paid_less = quote(&base, &*pool, &input, less, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|r| panic!("{what}: {r}"));
            assert!(paid_less.amount < pays, "{what}: {less} is paid as much");
            let at = usize::from(leg.amount_in_at.unwrap());
            let mut short = leg.clone();
            short.swap.data[at..at + 8].copy_from_slice(&less.to_le_bytes());
            venue_refuses(&base, &*pool, &req, &short, EXCEEDED_SLIPPAGE)
                .unwrap_or_else(|why| panic!("{what}: {less} written: {why}"));
            refused += 1;
        }
    }
    assert_eq!(
        (ran_all, refused),
        (14, 14),
        "legs run at their own input, refused at a hundredth less"
    );
}

/// **A leg for another wallet pays that wallet**, each way on every pool.
#[test]
fn a_leg_for_another_wallet_pays_that_wallet() {
    let mut paid_all = 0;
    let another = |r: LegReq| LegReq {
        recipient: ANOTHER,
        ..r
    };
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            assert!(MODULE.info().pays_another_wallet(&pair, &input), "{name}");
            let what = format!("{name}: {input} for another wallet");
            let (amount, pays) = priced(&base, &*pool, &input).unwrap();
            let mut bench = base.clone();
            let done = held(
                &what, &case, &mut bench, &*pool, &input, amount, &another, false,
            );
            assert_eq!(done.received, pays, "{what}");
            let output = pair.other(&input).unwrap().mint;
            let destination = dad_token::pda::ata(&ANOTHER, &TOKEN_PROGRAM, &output).unwrap();
            let account = dad_token::account::read(&bench.chain(), &destination).unwrap();
            assert_eq!((account.owner, account.amount), (ANOTHER, pays), "{what}");
            paid_all += 1;
        }
    }
    assert_eq!(paid_all, 14, "legs for another wallet");
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing and
/// extends nothing: the leg declares no rent, and the trader, who signs
/// and is named read-only, has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let (amount, _) = priced(&base, &*pool, &input).unwrap();
            let mut bench = base.clone();
            bench.payer = wallet(3);
            let trader = bench.trader;
            let lamports = bench.account(&trader).unwrap().lamports;
            let what = format!("{name}: {input}, another payer");
            held(
                &what, &case, &mut bench, &*pool, &input, amount, &as_is, false,
            );
            assert_eq!(bench.account(&trader).unwrap().lamports, lamports, "{what}");
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 14, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program takes, and it
/// pays what the module quotes for that amount.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for (input, built_for, written) in [
            (pair.quote.mint, 10_000_000_000u64, 3_333_333_333u64),
            (pair.base.mint, 1_000_000_000, 4_000_000_000),
        ] {
            let what = format!("{name}: {written} of {input} written over {built_for}");
            let other = quote(&base, &*pool, &input, written, Mode::ExactIn, Walk::WIDEST)
                .unwrap_or_else(|r| panic!("{what}: {r}"));
            let mut bench = base.clone();
            let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
            let ran = with_input(&mut bench, &*pool, &req, written)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (written, other.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                (
                    -ran.outcome.token_delta(&ran.leg.source),
                    ran.outcome.token_delta(&ran.leg.destination)
                ),
                (i128::from(written), i128::from(other.amount)),
                "{what}"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 14, "legs run with another input");
}

/// **A swap sent alone runs with the flags its leg gives**: with the
/// wallet's token accounts there before it and nothing beside the leg,
/// each way on every pool, the program pays the quote; with any one of
/// the twelve accounts the leg names writable named read-only, the
/// program refuses it (`ConstraintMut`). The trader signs read-only.
#[test]
fn a_swap_sent_alone_is_run_with_the_flags_its_leg_gives() {
    let (mut ran_all, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let (amount, _) = priced(&base, &*pool, &input).unwrap();
            let what = format!("{name}: {amount} of {input}, alone");
            let mut bench = base.clone();
            held(
                &what, &case, &mut bench, &*pool, &input, amount, &as_is, true,
            );
            ran_all += 1;
            let req = request(&base, &*pool, &input, amount, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &base.chain(), &base.clock()).unwrap();
            let metas = &leg.swap.accounts;
            assert_eq!(metas.iter().filter(|m| m.is_writable).count(), 12, "{what}");
            assert_eq!(
                metas
                    .iter()
                    .filter(|m| m.is_signer)
                    .map(|m| (m.pubkey, m.is_writable))
                    .collect::<Vec<_>>(),
                [(base.trader, false)],
                "{what}"
            );
            for (at, meta) in metas.iter().enumerate() {
                if !meta.is_writable {
                    continue;
                }
                let mut bench = base.clone();
                let trader = bench.trader;
                bench.fund(&trader, &input, &TOKEN_PROGRAM, amount).unwrap();
                bench.create_token_accounts(&leg).unwrap();
                let mut named = leg.clone();
                named.swap.accounts[at].is_writable = false;
                let why = bench
                    .run_alone(&named)
                    .err()
                    .unwrap_or_else(|| panic!("{what}: ran with account {at} read-only"));
                assert!(
                    why.contains(&format!("Custom({CONSTRAINT_MUT}))"))
                        && why.contains(&format!("Program {} failed", program::PROGRAM)),
                    "{what}: account {at} read-only: {why}"
                );
                refused += 1;
            }
        }
    }
    assert_eq!(
        (ran_all, refused),
        (14, 168),
        "swaps alone, refused read-only"
    );
}

/// A change written into the bench.
type Edit = Box<dyn Fn(&mut Bench)>;

/// `bytes` written into `key` at `at`, as an edit.
fn edit(key: Address, at: usize, bytes: Vec<u8>) -> Edit {
    Box::new(move |bench: &mut Bench| write(bench, &key, at, &bytes))
}

/// **What the module refuses on a written state, the programs refuse;
/// what it prices, they pay.** On each pool, from the state as recorded,
/// a field or two at a time, and a swap of each side the pool prices.
/// Where the module refuses, the leg is built on the state as recorded
/// and sent on the written one, and the refusal is the program's error
/// named; the module's own answer is asked of the pool opened again from
/// the written state.
#[test]
fn what_the_module_refuses_on_a_written_state_the_programs_refuse() {
    let (mut refused, mut paid, mut not_opened, mut stopped) = (0, 0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let key = pool_of(&case);
        let pool = open(&base, &case);
        let st = state(&base, &key);
        let pair = pool.pair();
        let slot = base.clock().slot;
        let now = base.clock().unix_timestamp as u64;
        for input in [pair.quote.mint, pair.base.mint] {
            let (amount, pays) = priced(&base, &*pool, &input).unwrap();
            let (gives, receives) = if input == st.token_a_mint {
                (st.a_vault, st.b_vault)
            } else {
                (st.b_vault, st.a_vault)
            };
            let (tv_in, tv_out) = (
                vault(&base, &gives).token_vault,
                vault(&base, &receives).token_vault,
            );
            // Each with whether its bytes say the pool trades: all but the
            // pool disabled, which the clock or another account refuses.
            let refusals: Vec<(&str, Vec<Edit>, Address, u32, bool)> = vec![
                (
                    "the pool disabled",
                    vec![edit(key, 233, vec![0])],
                    program::PROGRAM,
                    POOL_DISABLED,
                    false,
                ),
                (
                    "opening at the next slot",
                    vec![
                        edit(key, 475, vec![0]),
                        edit(key, 403, (slot + 1).to_le_bytes().to_vec()),
                    ],
                    program::PROGRAM,
                    POOL_DISABLED,
                    true,
                ),
                (
                    "opening at the next second",
                    vec![
                        edit(key, 475, vec![1]),
                        edit(key, 403, (now + 1).to_le_bytes().to_vec()),
                    ],
                    program::PROGRAM,
                    POOL_DISABLED,
                    true,
                ),
                (
                    "the input's vault disabled",
                    vec![edit(gives, 8, vec![0])],
                    program::VAULT_PROGRAM,
                    VAULT_DISABLED,
                    true,
                ),
                (
                    "the output's token vault an atom short",
                    vec![edit(tv_out, 64, (pays - 1).to_le_bytes().to_vec())],
                    TOKEN_PROGRAM,
                    INSUFFICIENT_FUNDS,
                    true,
                ),
                (
                    "the output's token vault frozen",
                    vec![edit(tv_out, 108, vec![2])],
                    TOKEN_PROGRAM,
                    ACCOUNT_FROZEN,
                    true,
                ),
                (
                    "the input's token vault frozen",
                    vec![edit(tv_in, 108, vec![2])],
                    TOKEN_PROGRAM,
                    ACCOUNT_FROZEN,
                    true,
                ),
            ];
            let req = request(&base, &*pool, &input, amount, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &base.chain(), &base.clock()).unwrap();
            for (label, edits, program_id, code, trades) in refusals {
                let what = format!("{name}: {input}: {label}");
                let mut written = base.clone();
                for edit in &edits {
                    edit(&mut written);
                }
                let again = MODULE
                    .open(&Candidate::account(key), &written.chain())
                    .unwrap();
                let answer = quote(
                    &written,
                    &*again,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                );
                assert!(
                    matches!(answer, Err(Refusal::Inactive(_) | Refusal::NoDepth)),
                    "{what}: {answer:?}"
                );
                trades_by_its_bytes(&MODULE, &written, &*again, trades, &what)
                    .unwrap_or_else(|why| panic!("{why}"));
                stopped += u32::from(!trades);
                let trader = written.trader;
                written
                    .fund(&trader, &input, &TOKEN_PROGRAM, amount)
                    .unwrap();
                let why = written
                    .run(&leg)
                    .err()
                    .unwrap_or_else(|| panic!("{what}: ran"));
                assert!(
                    is_the_venues(&why, &program_id, code),
                    "{what}: not {program_id}'s {code}: {why}"
                );
                refused += 1;
            }
            // An activation of a kind the program does not have: the
            // module does not open the pool.
            // Its bytes stop it.
            let mut written = base.clone();
            write(&mut written, &key, 475, &[2]);
            assert!(matches!(
                MODULE.open(&Candidate::account(key), &written.chain()),
                Err(Refusal::Unsupported(_))
            ));
            let data = written.account(&key).unwrap().data;
            assert_eq!(MODULE.trading(Role::Pool, &data), Some(false), "{name}");
            let trader = written.trader;
            written
                .fund(&trader, &input, &TOKEN_PROGRAM, amount)
                .unwrap();
            let why = written.run(&leg).err().unwrap();
            assert!(
                is_the_venues(&why, &program::PROGRAM, INVALID_ACTIVATION_TYPE),
                "{name}: {why}"
            );
            not_opened += 1;
            // What the module prices on a written state, the program pays.
            let priced_states: Vec<(&str, Vec<Edit>)> = vec![
                (
                    "opening at this slot",
                    vec![
                        edit(key, 475, vec![0]),
                        edit(key, 403, slot.to_le_bytes().to_vec()),
                    ],
                ),
                (
                    "opening at this second",
                    vec![
                        edit(key, 475, vec![1]),
                        edit(key, 403, now.to_le_bytes().to_vec()),
                    ],
                ),
                (
                    "the output's vault disabled",
                    vec![edit(receives, 8, vec![0])],
                ),
                (
                    "the input's vault enabled at 2",
                    vec![edit(gives, 8, vec![2])],
                ),
                (
                    "the input's vault not counting its shares",
                    vec![edit(gives, Vault::LP_SUPPLY_AT, vec![0])],
                ),
                (
                    "the output's vault not counting its shares",
                    vec![edit(receives, Vault::LP_SUPPLY_AT, vec![0])],
                ),
                (
                    "the output's token vault just enough",
                    vec![edit(tv_out, 64, pays.to_le_bytes().to_vec())],
                ),
            ];
            for (label, edits) in priced_states {
                let what = format!("{name}: {input}: {label}");
                let mut written = base.clone();
                for edit in &edits {
                    edit(&mut written);
                }
                let again = MODULE
                    .open(&Candidate::account(key), &written.chain())
                    .unwrap();
                trades_by_its_bytes(&MODULE, &written, &*again, true, &what)
                    .unwrap_or_else(|why| panic!("{why}"));
                held(
                    &what,
                    &case,
                    &mut written,
                    &*again,
                    &input,
                    amount,
                    &as_is,
                    false,
                );
                paid += 1;
            }
        }
    }
    assert_eq!(
        (refused, paid, not_opened, stopped),
        (98, 98, 14, 14),
        "written states refused by both, paid to the atom, not opened; refused and stopped by \
         their bytes"
    );
}

/// **A vault's locked profit is priced at the clock.** The clock is set
/// to a vault's last report and on through the six hours its profit
/// unlocks in: on each pool with a vault that holds profit from a
/// report, each way, the program pays the quote to the atom at every
/// stop, and the quote moves with the clock while profit is locked. A
/// second before the report the program's arithmetic stops, and the
/// module has no quote.
#[test]
fn a_vaults_locked_profit_is_priced_at_the_clock() {
    let (mut ran_all, mut moved, mut before) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let st = state(&fresh, &key);
        let reported = [st.a_vault, st.b_vault]
            .into_iter()
            .map(|v| vault(&fresh, &v))
            .filter(|v| v.locked_profit.last_updated_locked_profit > 0)
            .map(|v| v.locked_profit.last_report)
            .max();
        let Some(report) = reported else { continue };
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let mut last = None;
            for after in [0i64, 1, 3_600, 10_800, 21_599, 21_601] {
                let mut bench = fresh.clone();
                set_time(&mut bench, report as i64 + after);
                let what = format!("{name}: {input}, {after} s after the report");
                let done = held(
                    &what,
                    &case,
                    &mut bench,
                    &*pool,
                    &input,
                    1_000_000_000,
                    &as_is,
                    false,
                );
                if last.is_some_and(|last| last != done.received) {
                    moved += 1;
                }
                last = Some(done.received);
                ran_all += 1;
            }
            let mut bench = fresh.clone();
            set_time(&mut bench, report as i64 - 1);
            assert!(matches!(
                quote(
                    &bench,
                    &*pool,
                    &input,
                    1_000_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::Inactive(_))
            ));
            let mut at_report = fresh.clone();
            set_time(&mut at_report, report as i64);
            let req = request(&at_report, &*pool, &input, 1_000_000_000, 1, Mode::ExactIn);
            let leg = pool
                .leg(&req, &at_report.chain(), &at_report.clock())
                .unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &TOKEN_PROGRAM, 1_000_000_000)
                .unwrap();
            let why = bench.run(&leg).err().unwrap();
            assert!(
                is_the_venues(&why, &program::PROGRAM, MATH_OVERFLOW),
                "{name}: {why}"
            );
            before += 1;
        }
    }
    assert_eq!(
        (ran_all, moved, before),
        (84, 33, 14),
        "swaps at a stop of the clock, quotes the clock moved, refused before the report"
    );
}

/// **A depeg pool trades on the price it caches until it expires**: at
/// the cache, and three hundred and six hundred seconds after it, each
/// way, the program pays the quote; a second later the module has no
/// quote and builds no leg, and the leg built a second before is refused
/// by the program, which wants the stake pool's account to refresh the
/// price.
#[test]
fn a_depeg_pool_trades_on_its_cached_price_until_it_expires() {
    let (mut ran_all, mut expired) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let Some(cached) = depeg_cache(&fresh, &key) else {
            continue;
        };
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for age in [0u64, 300, BASE_CACHE_EXPIRES] {
                let mut bench = fresh.clone();
                set_time(&mut bench, (cached + age) as i64);
                let what = format!("{name}: {input}, the cache {age} s old");
                held(
                    &what,
                    &case,
                    &mut bench,
                    &*pool,
                    &input,
                    1_000_000_000,
                    &as_is,
                    false,
                );
                ran_all += 1;
            }
            let mut bench = fresh.clone();
            set_time(&mut bench, (cached + BASE_CACHE_EXPIRES) as i64);
            let req = request(&bench, &*pool, &input, 1_000_000_000, 1, Mode::ExactIn);
            let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            set_time(&mut bench, (cached + BASE_CACHE_EXPIRES + 1) as i64);
            assert!(matches!(
                quote(
                    &bench,
                    &*pool,
                    &input,
                    1_000_000_000,
                    Mode::ExactIn,
                    Walk::WIDEST
                ),
                Err(Refusal::Unsupported(_))
            ));
            assert!(pool.leg(&req, &bench.chain(), &bench.clock()).is_err());
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &TOKEN_PROGRAM, 1_000_000_000)
                .unwrap();
            let why = bench.run(&leg).err().unwrap();
            assert!(
                is_the_venues(&why, &program::PROGRAM, EXPIRED_CACHE),
                "{name}: {why}"
            );
            expired += 1;
        }
    }
    assert_eq!(
        (ran_all, expired),
        (12, 4),
        "swaps on a cache in date, refused past it"
    );
}

/// **A leg declares no less than its swap burns, on pools out of
/// balance.** Each pool with its share of one side cut to a hundredth
/// and to a ten-thousandth, each way, over amounts each eight times the
/// one before: every swap the module prices pays its quote to the atom,
/// and is held to all a swap is held to, its compute included. A stable
/// pool with its share of token A cut to a millionth takes all the turns
/// of Newton's method its program has, and its loop does not settle:
/// the module has no quote, the leg built all the same declares more
/// than a transaction has, and the program runs out of compute at the
/// most there is.
#[test]
fn a_leg_declares_no_less_than_its_swap_burns_on_pools_out_of_balance() {
    let (mut ran_all, mut past_a_transaction) = (0, 0);
    let (mut most, mut most_turns) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let key = pool_of(&case);
        let st = state(&base, &key);
        let stable = matches!(st.curve, Curve::Stable(_));
        for (lp, cut) in [
            (st.a_vault_lp, 100u64),
            (st.a_vault_lp, 10_000),
            (st.b_vault_lp, 100),
            (st.b_vault_lp, 10_000),
            (st.a_vault_lp, 1_000_000),
        ] {
            if cut == 1_000_000 && !stable {
                continue;
            }
            let mut written = base.clone();
            let shares = balance(&written, &lp);
            write(&mut written, &lp, 64, &(shares / cut).max(1).to_le_bytes());
            let pool = MODULE
                .open(&Candidate::account(key), &written.chain())
                .unwrap();
            let pair = pool.pair();
            for input in [pair.base.mint, pair.quote.mint] {
                let mut amount = 1_000u64;
                while amount < 1_000_000_000_000_000 {
                    let what = format!("{name}: {lp} cut to 1/{cut}, {amount} of {input}");
                    match priced_whole(&written, &key, &input, amount) {
                        Ok(whole) => {
                            let mut bench = written.clone();
                            // An atom under what it pays: the least
                            // slippage at which every swap runs.
                            let req = request(
                                &bench,
                                &*pool,
                                &input,
                                amount,
                                whole.output - 1,
                                Mode::ExactIn,
                            );
                            let ran: Ran = swap(&mut bench, &*pool, &req)
                                .unwrap()
                                .ran()
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            moves_what_the_leg_says(
                                &bench,
                                &case,
                                &*pool,
                                &req,
                                &ran,
                                (amount, whole.output),
                            )
                            .unwrap_or_else(|why| panic!("{what}: {why}"));
                            burns_what_is_declared(&*pool, &req, &ran)
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            assert_eq!(
                                ran.outcome.token_delta(&ran.leg.destination),
                                i128::from(whole.output),
                                "{what}"
                            );
                            assert!(
                                u64::from(ran.leg.compute_units) >= ran.leg_units(),
                                "{what}: burnt {} of {}",
                                ran.leg_units(),
                                ran.leg.compute_units
                            );
                            most = most.max(ran.leg_units());
                            most_turns = most_turns.max(whole.turns);
                            ran_all += 1;
                        }
                        Err(Refusal::Unsupported(_)) => {
                            // A loop that does not settle: no quote, and the
                            // program runs out of compute at the most a
                            // transaction has.
                            let mut bench = written.clone();
                            let req = request(&bench, &*pool, &input, amount, 1, Mode::ExactIn);
                            let sent = swap(&mut bench, &*pool, &req).unwrap();
                            assert!(sent.leg.compute_units > COMPUTE_UNITS_MOST, "{what}");
                            let why = sent.outcome.err().unwrap_or_else(|| panic!("{what}: ran"));
                            assert!(why.contains("exceeded CUs meter"), "{what}: {why}");
                            past_a_transaction += 1;
                        }
                        Err(_) => {}
                    }
                    amount *= 8;
                }
            }
        }
    }
    println!("burnt {most} at most, {most_turns} turns at most");
    assert_eq!(
        (ran_all, past_a_transaction, most_turns),
        (783, 28, 21),
        "swaps held, legs past what a transaction has, the most turns of a swap held"
    );
}

/// **Each part of what a leg declares covers its own, on vaults up to
/// 65,536 times as full.** On every recorded pool, both vaults written
/// to hold 16, 256, 4,096 and 65,536 times what they hold (their totals and
/// their token accounts, lamports and all), as recorded too, each side's
/// share cut to as
/// little as a 1,200,000th on a stable pool, each way, over amounts
/// each eight times the one before: every swap the module prices pays
/// its quote to the atom, asked an atom under it, and burns no more than
/// its leg declares. On a stable curve, where the numbers each turn of
/// Newton's method works on grow with the vaults, each part holds
/// whatever the other: between two swaps on one state whose turns are
/// two or more apart the burn grows by no more than the declared turn
/// for each, and what a swap burns past the declared turns is no more
/// than the declared rest.
#[test]
fn each_part_of_a_legs_compute_covers_its_own_on_fuller_vaults() {
    const SCALES: [u64; 5] = [1, 16, 256, 4_096, 65_536];
    let (mut ran_all, mut stable_swaps) = (0, 0);
    let (mut most_turns, mut most_cp, mut most_stable) = (0, 0, 0);
    let (mut worst_turn, mut worst_rest) = (0u64, 0u64);
    for (name, case, fresh) in recorded(CASES) {
        let recorded_state = ready(&case, &fresh);
        let key = pool_of(&case);
        let st = state(&recorded_state, &key);
        let stable = matches!(st.curve, Curve::Stable(_));
        // The two parts the module declares a stable swap at.
        let model = typed(&recorded_state, &key);
        let rest = u64::from(model.compute_units(0));
        let turn = u64::from(model.compute_units(1)) - rest;
        let cuts: &[(Address, u64)] = if stable {
            &[
                (st.a_vault_lp, 1),
                (st.a_vault_lp, 100),
                (st.b_vault_lp, 100),
                (st.a_vault_lp, 10_000),
                (st.b_vault_lp, 10_000),
                (st.a_vault_lp, 300_000),
                (st.b_vault_lp, 300_000),
                (st.a_vault_lp, 600_000),
                (st.b_vault_lp, 600_000),
                (st.a_vault_lp, 1_200_000),
                (st.b_vault_lp, 1_200_000),
            ]
        } else {
            &[
                (st.a_vault_lp, 1),
                (st.a_vault_lp, 10_000),
                (st.b_vault_lp, 10_000),
            ]
        };
        for scale in SCALES {
            let mut fuller = recorded_state.clone();
            for side in [st.a_vault, st.b_vault] {
                let total = vault(&fuller, &side).total_amount;
                let token_vault = vault(&fuller, &side).token_vault;
                let idle = balance(&fuller, &token_vault);
                let (Some(total), Some(more)) = (total.checked_mul(scale), idle.checked_mul(scale))
                else {
                    continue;
                };
                write(&mut fuller, &side, 11, &total.to_le_bytes());
                write(&mut fuller, &token_vault, 64, &more.to_le_bytes());
                // A token account of wrapped SOL holds its tokens as
                // lamports too: the program moves both.
                let mut account = fuller.account(&token_vault).unwrap();
                account.lamports = account.lamports.saturating_add(more - idle);
                fuller.svm.set_account(token_vault, account).unwrap();
            }
            for &(lp, cut) in cuts {
                let mut written = fuller.clone();
                let shares = balance(&written, &lp);
                write(&mut written, &lp, 64, &(shares / cut).max(1).to_le_bytes());
                let Ok(pool) = MODULE.open(&Candidate::account(key), &written.chain()) else {
                    continue;
                };
                for input in [pool.pair().base.mint, pool.pair().quote.mint] {
                    let mut on_this_state: Vec<(u16, u64)> = Vec::new();
                    let mut amount = 1_000u64;
                    while amount < 1_000_000_000_000_000_000 {
                        let what =
                            format!("{name}: x{scale}, {lp} cut to 1/{cut}, {amount} of {input}");
                        if let Ok(whole) = priced_whole(&written, &key, &input, amount) {
                            let mut bench = written.clone();
                            let req = request(
                                &bench,
                                &*pool,
                                &input,
                                amount,
                                whole.output - 1,
                                Mode::ExactIn,
                            );
                            let ran: Ran = swap(&mut bench, &*pool, &req)
                                .unwrap()
                                .ran()
                                .unwrap_or_else(|why| panic!("{what}: {why}"));
                            assert_eq!(
                                ran.outcome.token_delta(&ran.leg.destination),
                                i128::from(whole.output),
                                "{what}"
                            );
                            let burnt = ran.leg_units();
                            assert!(
                                u64::from(ran.leg.compute_units) >= burnt,
                                "{what}: burnt {burnt} of {}",
                                ran.leg.compute_units
                            );
                            if stable {
                                let past = burnt.saturating_sub(turn * u64::from(whole.turns));
                                assert!(past <= rest, "{what}: {past} past its turns");
                                worst_rest = worst_rest.max(past);
                                most_turns = most_turns.max(whole.turns);
                                most_stable = most_stable.max(burnt);
                                on_this_state.push((whole.turns, burnt));
                                stable_swaps += 1;
                            } else {
                                most_cp = most_cp.max(burnt);
                            }
                            ran_all += 1;
                        }
                        amount *= 8;
                    }
                    for &(fewer, less) in &on_this_state {
                        for &(more, burnt) in &on_this_state {
                            if more < fewer + 2 {
                                continue;
                            }
                            let a_turn = burnt.saturating_sub(less) / u64::from(more - fewer);
                            assert!(
                                a_turn <= turn,
                                "{name}: x{scale}, {lp} cut to 1/{cut}: {a_turn} a turn from \
                                 {fewer} to {more}"
                            );
                            worst_turn = worst_turn.max(a_turn);
                        }
                    }
                }
            }
        }
    }
    println!(
        "{ran_all} swaps, {stable_swaps} stable; {most_turns} turns at most; burnt {most_cp} at \
         most on a constant product, {most_stable} on a stable curve; a turn {worst_turn} at \
         most, {worst_rest} past the turns"
    );
    assert_eq!(
        (
            ran_all,
            stable_swaps,
            most_turns,
            most_cp,
            most_stable,
            worst_turn,
            worst_rest
        ),
        (7_327, 6_132, 23, 71_978, 183_200, 5_462, 60_082),
        "swaps, stable swaps, the most turns, the most burnt on each curve, the most a turn \
         cost on one state, the most burnt past the declared turns"
    );
}

/// **The pool a launch curve migrates into is where both modules derive
/// it.** The curve recorded among Meteora DBC's cases that migrated into
/// this program names its successor (`DbcPool::successor`); this module
/// derives the same address from the coin alone, under the config of the
/// migration's fee option, and opens it found from the coin: it is the
/// pool of this module's migrated case, of the curve's two mints. That
/// case was recorded from the coin: the record tool opened what `derive`
/// gave it.
#[test]
fn the_pool_a_migration_makes_is_where_both_modules_derive_it() {
    let (dbc_name, dbc_case, dbc_bench) = recorded("meteora-dbc-migrated-damm-v1").remove(0);
    let curve = dbc_case
        .accounts
        .iter()
        .find(|(_, a)| {
            dad_venue_meteora_dbc::MODULE.info().role(&a.owner, &a.data) == Some(Role::Pool)
        })
        .map(|(k, _)| *k)
        .unwrap();
    let dbc = dad_venue_meteora_dbc::DbcPool::at(curve, &dbc_bench.chain()).unwrap();
    let (owner, successor) = dbc.successor().unwrap();
    assert_eq!(owner, program::PROGRAM, "{dbc_name}");
    let (coin, quote_mint) = (dbc.pair().base.mint, dbc.pair().quote.mint);
    let derived = MODULE.derive(&coin);
    assert_eq!(derived.len(), 12);
    let found = derived
        .iter()
        .find(|candidate| candidate.pool == successor)
        .unwrap_or_else(|| panic!("{dbc_name}: not derived"));
    assert_eq!(found.mint, Some(coin));
    let option = program::MIGRATION_CONFIGS
        .iter()
        .position(|config| program::config_pool(config, &coin, &quote_mint) == Some(successor))
        .unwrap();
    assert_eq!(option, 0, "the fee option of the migration");
    let (_, case, fresh) = recorded("meteora-damm-v1-migrated").remove(0);
    assert_eq!(pool_of(&case), successor);
    let pool = MODULE.open(found, &fresh.chain()).unwrap();
    assert!(pool.pair().has(&coin) && pool.pair().has(&quote_mint));
    // Found from a mint that is not the pool's, it is not opened.
    assert!(matches!(
        MODULE.open(
            &Candidate::of_mint(successor, program::DERIVED_QUOTES[1]),
            &fresh.chain()
        ),
        Err(Refusal::Degenerate(_))
    ));
}

/// **What an amount is worth at the pool's price** (`Pool::at_spot`): with
/// the bound the pool declares for it (`Pool::small_trade_bound`), never
/// under what the program pays a swap of it; and its cost never over the
/// input of a swap that paid it and what the fee's floor leaves of an
/// atom of that input, `(amount · n) mod d` parts of `d − n`. At the
/// nearest of six sizes within a part in a thousand of it, each way on
/// every pool where a swap pays a thousand atoms or more.
#[test]
fn what_an_amount_is_worth_at_the_price_bounds_what_a_swap_pays() {
    let (mut held_all, mut near, mut bounded) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let base = ready(&case, &fresh);
        let pool = open(&base, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let mut nearest = u64::MAX;
            for amount in [
                1_000u64,
                10_000,
                100_000,
                10_000_000,
                1_000_000_000,
                100_000_000_000,
            ] {
                let what = format!("{name}: {amount} of {input}");
                let Ok(quoted) = quote(&base, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                else {
                    continue;
                };
                let chain = base.chain();
                let clock = base.clock();
                let worth = pool
                    .at_spot(&query(&input, amount, &chain, &clock))
                    .unwrap();
                let cost = pool
                    .at_spot(&Query {
                        mode: Mode::ExactOut,
                        ..query(&input, quoted.amount, &chain, &clock)
                    })
                    .unwrap();
                let bound = beats(&base, &*pool, &input, amount, Mode::ExactIn);
                let fees = state(&base, &pool.key()).fees;
                let (n, d) = (
                    u128::from(fees.trade_numerator),
                    u128::from(fees.trade_denominator),
                );
                let floor = match n {
                    0 => 0,
                    n => u128::from(amount) * n % d / (d - n),
                };
                let mut bench = base.clone();
                let done = held(
                    &what, &case, &mut bench, &*pool, &input, amount, &as_is, false,
                );
                assert!(
                    worth + bound >= done.received,
                    "{what}: worth {worth} and {bound}, paid {}",
                    done.received
                );
                bounded += u32::from(bound != 0);
                assert!(
                    u128::from(cost) <= u128::from(amount) + floor,
                    "{what}: costs {cost}, took {amount}"
                );
                if done.received >= 1_000 {
                    // In 128 bits: the gap of a large swap times a million
                    // can pass 64.
                    let gap = u128::from(worth.saturating_sub(done.received)) * 1_000_000
                        / u128::from(done.received);
                    nearest = nearest.min(u64::try_from(gap).unwrap_or(u64::MAX));
                }
                held_all += 1;
            }
            // A side whose swaps pay under a thousand atoms says nothing of
            // nearness: an atom is a part in a thousand there.
            if nearest != u64::MAX {
                assert!(
                    nearest <= 1_000,
                    "{name}: {input}: nearest {nearest} millionths"
                );
                near += 1;
            }
        }
    }
    assert_eq!(
        (held_all, near, bounded),
        (80, 13, 3),
        "amounts held, sides within a part in a thousand, amounts with a bound"
    );
}

/// **A pool is followed swap by swap**: four swaps in a row, two each way,
/// each priced on the pool opened again from the accounts the swap before
/// left ([`Pool::reopen`]), pay their quotes to the atom.
#[test]
fn a_pool_is_followed_swap_by_swap() {
    let mut ran_all = 0;
    for (name, case, fresh) in recorded(CASES) {
        let mut bench = ready(&case, &fresh);
        let mut pool = open(&bench, &case);
        let pair = pool.pair();
        for (step, input) in [
            pair.quote.mint,
            pair.base.mint,
            pair.base.mint,
            pair.quote.mint,
        ]
        .into_iter()
        .enumerate()
        {
            let (amount, _) = priced(&bench, &*pool, &input).unwrap();
            let amount = amount.saturating_mul(1_000).min(1_000_000_000_000);
            let what = format!("{name}: step {step}, {amount} of {input}");
            held(
                &what, &case, &mut bench, &*pool, &input, amount, &as_is, false,
            );
            pool = pool.reopen(&bench.chain()).unwrap().unwrap();
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 28, "swaps in a row");
}

/// **The module registers beside the others**, and a feed finds its pool
/// and its vaults by their owners and first bytes.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_meteora_dbc::MODULE,
        &dad_venue_orca_whirlpool::MODULE,
        &dad_venue_pumpfun::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_clmm::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
        &dad_venue_raydium_v4::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("meteora-damm-v1-sol-usdc").remove(0);
    let key = pool_of(&case);
    let roles_of = |account: &dad_conformance::Recorded| -> Vec<(Address, Role)> {
        registry
            .roles(&account.owner, &account.data)
            .map(|(venue, role)| (venue.info().program, role))
            .collect()
    };
    let account = &case.accounts[&key];
    assert_eq!(roles_of(account), [(program::PROGRAM, Role::Pool)]);
    let st = PoolState::decode(&account.data).unwrap();
    for v in [st.a_vault, st.b_vault] {
        assert_eq!(
            roles_of(&case.accounts[&v]),
            [(program::PROGRAM, Role::Other)]
        );
    }
    assert!(std::ptr::eq(
        registry.by_program(&program::PROGRAM).unwrap().info(),
        MODULE.info()
    ));
}

/// **The programs of the cases are the builds the module says it was
/// proved against**, the pools' and the vaults', and their images on
/// chain are as long as the module and `dad-tx` declare them.
#[test]
fn the_module_names_the_builds_and_the_images_the_cases_ran() {
    let info = MODULE.info();
    let mut images = 0;
    let mut cases_ran = std::collections::BTreeSet::new();
    for (name, case, _) in recorded(CASES) {
        for (program, build) in &case.programs {
            assert!(build.deployed_slot <= case.slot, "{name}: {program}");
        }
        for program in [info.program, program::VAULT_PROGRAM] {
            let ran = case
                .programs
                .get(&program)
                .unwrap_or_else(|| panic!("{name}: {program} is not in the case"));
            cases_ran.insert((program, ran.sha256, ran.deployed_slot));
            assert!(
                info.proved.iter().any(|build| build.program == program
                    && build.sha256 == ran.sha256
                    && build.deployed_slot == ran.deployed_slot),
                "{name}: {program} deployed at {} with SHA-256 {} is not in `proved`",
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
    assert_eq!(images, 35, "images held to the chain's");
    for build in info.proved {
        if build.deployed_slot == BUILD_BEFORE {
            continue;
        }
        assert!(
            cases_ran.contains(&(build.program, build.sha256, build.deployed_slot)),
            "{}: in the module's `proved`, and no case ran it",
            build.program
        );
    }
    assert_eq!(
        (info.proved.len(), cases_ran.len()),
        (3, 2),
        "builds the module names, the one before the chain's among them; builds the cases ran"
    );
    assert_eq!(info.program, program::PROGRAM);
}

/// **A stable curve's invariant is found from what goes in and what
/// comes out**, in that order, as the program finds it: the order of the
/// two balances moves the rounding of the invariant, and on a few swaps
/// the payment by an atom. On both stable pools of dollars written at
/// amplifications of 10 to 8,000 and with either side's share cut to as
/// little as a 97th, each way, the swaps whose payment the other order
/// (token A's balance first) would move are run on the program, and pay
/// the module's quote.
#[test]
fn a_stable_invariant_is_found_from_the_input_then_the_output() {
    use dad_venue_meteora_damm_v1::price::{stable_d, stable_y};
    let (mut looked, mut moved) = (0u32, 0u32);
    for (name, case, recorded_bench) in recorded(CASES) {
        let key = pool_of(&case);
        let st = state(&recorded_bench, &key);
        let Curve::Stable(stable) = st.curve else {
            continue;
        };
        if stable.depeg.kind != DepegKind::None {
            continue;
        }
        assert_eq!((stable.multiplier_a, stable.multiplier_b), (1, 1), "{name}");
        for amp in [10u64, 100, 1_000, 8_000] {
            for (lp, cut) in [1u64, 3, 7, 13, 29, 53, 97]
                .into_iter()
                .flat_map(|cut| [(st.a_vault_lp, cut), (st.b_vault_lp, cut)])
            {
                let mut fresh = recorded_bench.clone();
                let shares = balance(&fresh, &lp);
                write(&mut fresh, &lp, 64, &(shares / cut).to_le_bytes());
                write(&mut fresh, &key, 875, &amp.to_le_bytes());
                let pool = open(&fresh, &case);
                let (reserve_a, reserve_b) = typed(&fresh, &key)
                    .tracked_reserves(&fresh.chain(), &fresh.clock())
                    .unwrap();
                let ann = u128::from(amp) * 2;
                for a_to_b in [true, false] {
                    let input = if a_to_b {
                        st.token_a_mint
                    } else {
                        st.token_b_mint
                    };
                    let (x, y) = if a_to_b {
                        (u128::from(reserve_a), u128::from(reserve_b))
                    } else {
                        (u128::from(reserve_b), u128::from(reserve_a))
                    };
                    // The other order: the invariant from token A, then B.
                    let (d_other, _, _) = if a_to_b {
                        stable_d(ann, x, y).unwrap()
                    } else {
                        stable_d(ann, y, x).unwrap()
                    };
                    let out_vault = vault(&fresh, if a_to_b { &st.b_vault } else { &st.a_vault });
                    let unlocked = u128::from(
                        out_vault
                            .unlocked(fresh.clock().unix_timestamp as u64)
                            .unwrap(),
                    );
                    let count = u128::from(out_vault.lp_supply.unwrap());
                    let mut amount = 1_000u64;
                    let most = (x / 100) as u64;
                    while amount < most {
                        amount = amount + amount / 11 + 13;
                        let Ok(whole) = priced_whole(&fresh, &key, &input, amount) else {
                            continue;
                        };
                        looked += 1;
                        let Some((new_y, _, _)) =
                            stable_y(ann, x + u128::from(whole.curve_in), d_other)
                        else {
                            continue;
                        };
                        let Some(other_curve) = y.checked_sub(new_y + 1) else {
                            continue;
                        };
                        let other_paid = (other_curve * count / unlocked * unlocked / count) as u64;
                        if other_paid == whole.output {
                            continue;
                        }
                        let mut bench = fresh.clone();
                        let what = format!(
                            "{name}: amp {amp}, {lp} over {cut}, {amount} of {input}, the \
                             other order paying {other_paid}"
                        );
                        let done = held(
                            &what, &case, &mut bench, &*pool, &input, amount, &as_is, false,
                        );
                        assert_eq!(done.received, whole.output, "{what}");
                        println!("{what}: the program paid {}", done.received);
                        moved += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        (looked, moved),
        (29_812, 326),
        "swaps looked at, swaps the other order would pay otherwise"
    );
}

/// **A constant product whose input's reserve a swap takes past the
/// product of the two has no swap**: the program's curve divides the
/// product by the new reserve and has no answer where that is nothing
/// (`ZeroTradingTokens`), whatever the output the product would pay,
/// which is nearly all the pool holds. On each constant-product pool, each way
/// where a u64 reaches it: the largest amount the module quotes is paid
/// its quote, and an atom more is refused by both.
#[test]
fn a_swap_past_the_product_of_a_constant_product_is_refused_by_both() {
    let (mut paid, mut refused) = (0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        if state(&fresh, &key).curve != Curve::ConstantProduct {
            continue;
        }
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let quotes = |amount: u64| {
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).is_ok()
            };
            if quotes(u64::MAX) {
                continue;
            }
            // The largest amount quoted, from one that is.
            let (mut yes, mut no) = (1_000_000_000u64, u64::MAX);
            assert!(quotes(yes), "{name}: {input}");
            while no - yes > 1 {
                let middle = yes + (no - yes) / 2;
                if quotes(middle) {
                    yes = middle;
                } else {
                    no = middle;
                }
            }
            let what = format!("{name}: {yes} of {input}");
            assert_eq!(
                quote(&fresh, &*pool, &input, no, Mode::ExactIn, Walk::WIDEST),
                Err(Refusal::NoDepth),
                "{what}"
            );
            let mut bench = fresh.clone();
            held(&what, &case, &mut bench, &*pool, &input, yes, &as_is, false);
            paid += 1;
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, no, 1, Mode::ExactIn);
            let why = swap(&mut bench, &*pool, &req)
                .unwrap()
                .outcome
                .err()
                .unwrap_or_else(|| panic!("{what}: an atom more ran"));
            assert!(
                is_the_venues(&why, &program::PROGRAM, ZERO_TRADING_TOKENS),
                "{what}: {why}"
            );
            refused += 1;
        }
    }
    assert_eq!(
        (paid, refused),
        (2, 2),
        "the largest swaps paid, an atom more refused"
    );
}

/// **A stable pool whose invariant is past 2⁶⁴ is priced as the program
/// prices it**: on the depeg pool of SOL and a share of an SPL stake
/// pool, written with each vault worth sixteen times as much (its total,
/// and the token account of the share's vault, which pays), SOL in at
/// four sizes: the invariant at one scale is past 2⁶⁴, its square past a
/// u128, and the program pays the module's quote to the atom.
#[test]
fn a_stable_invariant_past_two_to_the_sixty_four_is_the_programs() {
    use dad_venue_meteora_damm_v1::price::stable_d;
    let mut paid = 0;
    let (name, case, fresh) = recorded("meteora-damm-v1-depeg-spl-stake").remove(0);
    let mut bench = ready(&case, &fresh);
    let key = pool_of(&case);
    let st = state(&bench, &key);
    let Curve::Stable(stable) = st.curve else {
        panic!("{name}: not stable");
    };
    for v in [st.a_vault, st.b_vault] {
        let total = vault(&bench, &v).total_amount;
        write(&mut bench, &v, 11, &(total * 16).to_le_bytes());
    }
    let paying = vault(&bench, &st.b_vault).token_vault;
    let idle = balance(&bench, &paying);
    write(&mut bench, &paying, 64, &(idle * 16).to_le_bytes());
    let pool = open(&bench, &case);
    let (reserve_a, reserve_b) = typed(&bench, &key)
        .tracked_reserves(&bench.chain(), &bench.clock())
        .unwrap();
    let x = u128::from(reserve_a) * 1_000_000;
    let y = u128::from(reserve_b) * u128::from(stable.depeg.base_virtual_price);
    let (d, _, settled) = stable_d(u128::from(stable.amp) * 2, x, y).unwrap();
    assert!(settled && d > u128::from(u64::MAX), "{name}: {d}");
    for amount in [
        1_000_000u64,
        1_000_000_000,
        100_000_000_000,
        10_000_000_000_000,
    ] {
        let mut after = bench.clone();
        let what = format!("{name}, sixteen times: {amount} of SOL");
        held(
            &what,
            &case,
            &mut after,
            &*pool,
            &st.token_a_mint,
            amount,
            &as_is,
            false,
        );
        paid += 1;
    }
    assert_eq!(paid, 4);
}
