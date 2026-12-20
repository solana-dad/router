//! **The Gavel module against Ellipsis Labs' Plasma program.**
//!
//! Every recorded pool (the deepest, of SOL and 30 basis points all the
//! protocol's; a thin one; one of no fee; one whose fee the LPs share; one
//! quoted in another token than SOL; and one with no LP shares) is opened by
//! the module from the bench's accounts. The module quotes, builds, and the
//! program runs what it built with a slippage of zero, each way and pinned
//! either way: a quote one atom past what the program pays is refused by
//! the program for its limit.
//!
//! The virtual order of a window is proved on the program's own states: a
//! swap moves a pool, and in the same window the swaps the other way are
//! paid the order and then the curve, as the module quotes them; in the
//! next window there is no order.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, quote, recorded, request, short_by_an_atom, swap, unaccounted, with_input, Ran,
};
use dad_conformance::{Bench, Case};
use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::{
    check, Address, Candidate, Decline, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_gavel::accounts::PoolState;
use dad_venue_gavel::program::PROGRAM;
use dad_venue_gavel::{trade, GavelPool, MODULE};

const CASES: &str = "gavel-";

/// The case of a pool with no LP shares: opened, not priced.
const EMPTY: &str = "gavel-empty";

/// The program's error for a swap past its limit, a balance short or a
/// recipient's account not the signer's: a builtin, `InvalidArgument`.
const INVALID_ARGUMENT: &str = "InvalidArgument";
/// Its error for a swap its arithmetic refuses (`Swap failed`):
/// `InvalidAccountData`.
const INVALID_ACCOUNT_DATA: &str = "InvalidAccountData";
/// Its error for a token account that is not the signer's.
const ILLEGAL_OWNER: &str = "IllegalOwner";

/// A wallet that is not the bench's trader.
const ANOTHER: Address = wallet(WALLETS - 1);

/// The amounts a pool is asked for, each way.
const LADDER: [u64; 7] = [
    1,
    1_000,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
];

/// The cases whose pool the module prices.
fn priced_cases() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(name, _, _)| name != EMPTY)
        .collect()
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

/// The same, as the module's own type.
fn typed(bench: &Bench, case: &Case) -> GavelPool {
    GavelPool::at(pool_of(case), &bench.chain()).unwrap()
}

/// Whether `why`, the bench's word for a transaction that failed, is the
/// Plasma program's own refusal with the builtin `error`.
fn refused_with(why: &str, error: &str) -> bool {
    why.split_once(" | ").is_some_and(|(e, whose)| {
        e.starts_with("InstructionError(")
            && e.ends_with(&format!(", {error})"))
            && whose.starts_with(&format!("Program {PROGRAM} failed"))
    })
}

/// Whether `why` is a refusal of the program for a swap it does not run:
/// its limit or its arithmetic.
fn refused_by_the_program(why: &str) -> bool {
    refused_with(why, INVALID_ARGUMENT) || refused_with(why, INVALID_ACCOUNT_DATA)
}

/// **The same swap one atom short is refused by the program for its
/// limit**: asked one atom more than it pays, or, pinned, allowed one atom
/// less than it takes. The trader holds what the swap takes, so it is not
/// for want of tokens.
fn an_atom_short(bench: &Bench, pool: &dyn Pool, req: &LegReq) -> Result<String, String> {
    let leg = pool
        .leg(&short_by_an_atom(req), &bench.chain(), &bench.clock())
        .map_err(|decline| format!("no leg: {decline}"))?;
    let mut bench = bench.clone();
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    let trader = bench.trader;
    bench.fund(&trader, &side.mint, &side.token_program, req.max_in())?;
    match bench.run(&leg) {
        Err(why) if refused_with(&why, INVALID_ARGUMENT) => Ok(why),
        Err(why) => Err(format!("refused, and not for its limit: {why}")),
        Ok(_) => Err("the program ran a swap an atom past its limit".into()),
    }
}

/// The fees the pool's account has accumulated, the LPs' and the
/// protocol's.
fn fees(bench: &Bench, key: &Address) -> u64 {
    let state = PoolState::decode(&bench.account(key).unwrap().data).unwrap();
    state.lp_fees + state.protocol_fees
}

/// **A swap at its quote, held**: one atom short, the program refuses it
/// for its limit; sent, it moves the quote to the atom (by `holds`); the
/// fee the quote states is what the pool's account added to its fees; and
/// the leg declares no less compute than it burnt. The units burnt.
fn held(
    name: &str,
    case: &Case,
    bench: &mut Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> u64 {
    let pool = open(bench, case);
    let key = pool_of(case);
    let what = format!("{name}: {amount} of {input}, {mode:?}");
    let quoted = quote(bench, &*pool, input, amount, mode, Walk::WIDEST)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, quoted.amount),
        Mode::ExactOut => (quoted.amount, amount),
    };
    let req = request(bench, &*pool, input, amount_in, amount_out, mode);
    an_atom_short(bench, &*pool, &req).unwrap_or_else(|why| panic!("{what}: an atom short: {why}"));
    let before = fees(bench, &key);
    let ran = swap(bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, &*pool, &req, &ran, (amount_in, amount_out))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let paid = -ran.outcome.token_delta(&ran.leg.source);
    let received = ran.outcome.token_delta(&ran.leg.destination);
    assert_eq!(
        (paid, received),
        (i128::from(amount_in), i128::from(amount_out)),
        "{what}: paid and received"
    );
    assert_eq!(
        quoted.fee_mint,
        pool.pair().quote.mint,
        "{what}: the fee's mint"
    );
    assert_eq!(
        fees(bench, &key) - before,
        quoted.fee_amount,
        "{what}: the fee"
    );
    let units = ran.leg_units();
    assert!(
        units <= u64::from(ran.leg.compute_units),
        "{what}: burnt {units}, declared {}",
        ran.leg.compute_units
    );
    println!(
        "ROW {name} {} {mode:?} {amount} {} {}",
        *input == pool.pair().base.mint,
        quoted.amount,
        quoted.fee_amount
    );
    units
}

/// The swap the module refuses for the depth, sent with no limit: the
/// program refuses it too.
fn refused_by_both(
    name: &str,
    case: &Case,
    fresh: &Bench,
    input: &Address,
    amount: u64,
    mode: Mode,
) {
    let pool = open(fresh, case);
    let mut bench = fresh.clone();
    let req = match mode {
        Mode::ExactIn => request(&bench, &*pool, input, amount, 1, Mode::ExactIn),
        Mode::ExactOut => request(&bench, &*pool, input, u64::MAX / 4, amount, Mode::ExactOut),
    };
    let side = pool.pair().side(input).unwrap();
    let trader = bench.trader;
    bench
        .fund(&trader, &side.mint, &side.token_program, req.max_in())
        .unwrap();
    let why = swap(&mut bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{name}: {decline}"))
        .outcome
        .err()
        .unwrap_or_else(|| {
            panic!("{name}: {amount} of {input}, {mode:?}: the module refuses and the program ran")
        });
    assert!(
        refused_by_the_program(&why),
        "{name}: {amount} of {input}, {mode:?}: not the program's own refusal: {why}"
    );
}

/// **A case holds what its swaps read and name**: every account the
/// module asks for, each way, and every account a leg names, for each of
/// the bench's wallets, was recorded or was asked for at the slot and
/// found absent.
#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    let (mut read, mut named) = (0, 0);
    for (name, case, fresh) in priced_cases() {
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
                        "{what}: wallet {who}: named"
                    );
                }
            }
        }
    }
    println!("accounts read {read}, named {named}");
    assert_eq!((read, named), (0, 2_560), "accounts read, accounts named");
}

/// **A swap pays what the module quoted, to the atom**, each way and at
/// every size, on every pool; where the module has no number for the
/// depth, the program refuses the swap.
#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    for (name, case, fresh) in priced_cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(_) => {
                        let units = held(
                            &name,
                            &case,
                            &mut fresh.clone(),
                            &input,
                            amount,
                            Mode::ExactIn,
                        );
                        least = least.min(units);
                        most = most.max(units);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        refused_by_both(&name, &case, &fresh, &input, amount, Mode::ExactIn);
                        println!(
                            "ROW {name} {} ExactIn {amount} no_depth",
                            input == pair.base.mint
                        );
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
    }
    println!("a swap burnt {least} to {most} compute units");
    assert_eq!(
        (ran_all, refused),
        (59, 11),
        "swaps to the atom, refused by both"
    );
}

/// **A swap that pins its output takes what the module quoted, to the
/// atom**, either way; where the module has no number the program refuses
/// the swap.
#[test]
fn a_pinned_swap_takes_what_the_module_quoted_to_the_atom() {
    let (mut ran_all, mut refused) = (0, 0);
    let (mut least, mut most) = (u64::MAX, 0);
    for (name, case, fresh) in priced_cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            for amount in LADDER {
                match quote(&fresh, &*pool, &input, amount, Mode::ExactOut, Walk::WIDEST) {
                    Ok(_) => {
                        let units = held(
                            &name,
                            &case,
                            &mut fresh.clone(),
                            &input,
                            amount,
                            Mode::ExactOut,
                        );
                        least = least.min(units);
                        most = most.max(units);
                        ran_all += 1;
                    }
                    Err(Refusal::NoDepth) => {
                        refused_by_both(&name, &case, &fresh, &input, amount, Mode::ExactOut);
                        println!(
                            "ROW {name} {} ExactOut {amount} no_depth",
                            input == pair.base.mint
                        );
                        refused += 1;
                    }
                    Err(other) => panic!("{name}: {amount} of {input}: {other}"),
                }
            }
        }
    }
    println!("a pinned swap burnt {least} to {most} compute units");
    assert_eq!(
        (ran_all, refused),
        (62, 8),
        "pinned swaps to the atom, refused by both"
    );
}

/// **The virtual order of a window is the program's**: on every pool, a
/// swap of a hundredth of a reserve moves it; in the same window a swap
/// the other way, at each size and pinned either way, is paid what the
/// module quotes on the pool as the first left it, which fills the order
/// at the snapshot's price first (the module says there is one); a few
/// seconds on, in another window, there is no order and the swaps are
/// paid the curve, as quoted.
#[test]
fn the_order_of_a_window_is_paid_as_the_module_quotes_it() {
    let (mut in_window, mut next_window) = (0, 0);
    for (name, case, fresh) in priced_cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for first in [pair.quote.mint, pair.base.mint] {
            let buy_first = first == pair.quote.mint;
            let then = if buy_first {
                pair.base.mint
            } else {
                pair.quote.mint
            };
            let reserve = if buy_first {
                typed(&fresh, &case).amm().quote
            } else {
                typed(&fresh, &case).amm().base
            };
            let mut moved = fresh.clone();
            held(
                &name,
                &case,
                &mut moved,
                &first,
                (reserve / 100).max(1),
                Mode::ExactIn,
            );
            let own = typed(&moved, &case);
            let at = own.amm().at_slot(moved.clock().slot);
            let order = at.order(!buy_first).unwrap();
            assert!(
                order.base > 0 && order.quote > 0,
                "{name}: no order after a swap of {first}"
            );
            for amount in [1_000u64, 1_000_000, 100_000_000, 10_000_000_000] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let after = open(&moved, &case);
                    if quote(&moved, &*after, &then, amount, mode, Walk::WIDEST).is_err() {
                        continue;
                    }
                    held(&name, &case, &mut moved.clone(), &then, amount, mode);
                    in_window += 1;
                }
            }
            let mut later = moved.clone();
            later.advance(2);
            let own = typed(&later, &case);
            let at = own.amm().at_slot(later.clock().slot);
            assert_eq!(
                at.order(!buy_first).unwrap(),
                Default::default(),
                "{name}: an order in the next window"
            );
            for amount in [1_000_000u64, 10_000_000_000] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let after = open(&later, &case);
                    if quote(&later, &*after, &then, amount, mode, Walk::WIDEST).is_err() {
                        continue;
                    }
                    held(&name, &case, &mut later.clone(), &then, amount, mode);
                    next_window += 1;
                }
            }
        }
    }
    assert_eq!(
        (in_window, next_window),
        (71, 35),
        "swaps in the window, in the next"
    );
}

/// **A leg for another wallet is declined, and the program pays only its
/// signer**: either way, a swap that pays another wallet's token account
/// is refused by the program.
#[test]
fn the_program_pays_only_the_wallet_that_signs() {
    let mut refused = 0;
    for (name, case, fresh) in priced_cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let what = format!("{name}: {input}");
            assert!(!MODULE.info().pays_another_wallet(&pair, &input), "{what}");
            let (amount, pays) = LADDER[2..]
                .iter()
                .find_map(|amount| {
                    quote(&fresh, &*pool, &input, *amount, Mode::ExactIn, Walk::WIDEST)
                        .ok()
                        .map(|quoted| (*amount, quoted.amount))
                })
                .unwrap_or_else(|| panic!("{what}: no amount priced"));
            let req = LegReq {
                recipient: ANOTHER,
                ..request(&fresh, &*pool, &input, amount, pays, Mode::ExactIn)
            };
            assert!(
                matches!(
                    pool.leg(&req, &fresh.chain(), &fresh.clock()),
                    Err(Decline::Recipient(_))
                ),
                "{what}"
            );
            check::descriptor(
                &MODULE,
                &*pool,
                &LegReq {
                    recipient: fresh.trader,
                    ..req
                },
                &ANOTHER,
                &fresh.chain(),
                &fresh.clock(),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
            let mut bench = fresh.clone();
            let output = if input == pair.quote.mint {
                pair.base.mint
            } else {
                pair.quote.mint
            };
            let theirs = bench.fund(&ANOTHER, &output, &TOKEN_PROGRAM, 0).unwrap();
            let trader = bench.trader;
            bench
                .fund(&trader, &input, &TOKEN_PROGRAM, 1_000_000)
                .unwrap();
            let req = request(&bench, &*pool, &input, 1_000_000, 0, Mode::ExactIn);
            let mut leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
            let at = leg
                .swap
                .accounts
                .iter()
                .position(|meta| meta.pubkey == leg.destination)
                .unwrap();
            leg.swap.accounts[at].pubkey = theirs;
            leg.token_accounts.retain(|account| account.mint == input);
            let why = bench.run(&leg).unwrap_err();
            assert!(refused_with(&why, ILLEGAL_OWNER), "{what}: {why}");
            refused += 1;
        }
    }
    assert_eq!(refused, 10);
}

/// **Another wallet pays**: the fee and the token accounts are the
/// payer's, the swap's amounts the trader's. A swap creates nothing: the
/// leg declares no rent, and the trader has the lamports it had.
#[test]
fn a_swap_another_wallet_pays_for_costs_the_trader_its_amounts_only() {
    let mut ran_all = 0;
    for (name, case, fresh) in priced_cases() {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let amount = 1_000_000;
            let Ok(quoted) = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            else {
                continue;
            };
            let what = format!("{name}: {amount} of {input}, another payer");
            let mut bench = fresh.clone();
            bench.payer = wallet(3);
            let trader = bench.trader;
            let lamports = bench.account(&trader).unwrap().lamports;
            let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                bench.account(&trader).unwrap().lamports,
                lamports,
                "{what}: the trader's lamports"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 8, "swaps another wallet paid for");
}

/// **The input a leg says it takes is where it says** (`amount_in_at`):
/// another amount written there is the amount the program swaps, and it
/// pays what the module quotes for that amount. A pinned leg says none.
#[test]
fn another_amount_written_where_the_leg_says_is_the_amount_traded() {
    let mut ran_all = 0;
    for (name, case, fresh) in priced_cases() {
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
            let pinned = request(&fresh, &*pool, &input, built_for, 1, Mode::ExactOut);
            assert_eq!(
                pool.leg(&pinned, &fresh.chain(), &fresh.clock())
                    .unwrap()
                    .amount_in_at,
                None,
                "{what}"
            );
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, built_for, 1, Mode::ExactIn);
            let ran: Ran = with_input(&mut bench, &*pool, &req, written)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            holds(&bench, &case, &*pool, &req, &ran, (written, other.amount))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(other.amount),
                "{what}"
            );
            ran_all += 1;
        }
    }
    assert_eq!(ran_all, 9, "swaps of another amount");
}

/// The swap `side`, pinned `exact_in` at `amount` with no limit, written
/// by hand on `pool`'s accounts for the bench's trader, who holds `holds`
/// of its input: what the program does with a swap the module builds no
/// leg for.
fn by_hand(
    bench: &Bench,
    key: &Address,
    state: &PoolState,
    buy: bool,
    amount: u64,
    holds: u64,
) -> Result<(), String> {
    let mut bench = bench.clone();
    let trader = bench.trader;
    let (input, output) = if buy {
        (state.quote.mint, state.base.mint)
    } else {
        (state.base.mint, state.quote.mint)
    };
    bench.fund(&trader, &input, &TOKEN_PROGRAM, holds)?;
    bench.fund(&trader, &output, &TOKEN_PROGRAM, 0)?;
    let ata = |mint: &Address| pda::ata(&trader, &TOKEN_PROGRAM, mint).unwrap();
    let ix = trade::swap(
        &trade::Accounts {
            pool: *key,
            trader,
            base_account: ata(&state.base.mint),
            quote_account: ata(&state.quote.mint),
            base_vault: state.base.vault,
            quote_vault: state.quote.vault,
        },
        if buy {
            trade::Side::Buy
        } else {
            trade::Side::Sell
        },
        true,
        amount,
        0,
    );
    bench.send(&[ix]).map(|_| ())
}

/// **Where a pool stops, the program stops**: a pool with no LP shares (its
/// vaults closed) is refused by the module (`inactive`, its leg declined)
/// and by the program;
/// the deep pool with its recipients' shares written to nothing is too,
/// and with them written back it trades.
#[test]
fn a_pool_that_does_not_swap_is_refused_by_both() {
    let mut refused = 0;
    for (name, case, fresh) in recorded(CASES) {
        let key = pool_of(&case);
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        let state = PoolState::decode(&fresh.account(&key).unwrap().data).unwrap();
        let mut stopped = fresh.clone();
        if name != EMPTY {
            let mut account = stopped.account(&key).unwrap();
            for i in 0..3 {
                let at = PoolState::FEE_RECIPIENTS_AT
                    + i * PoolState::FEE_RECIPIENT_LEN
                    + PoolState::SHARES_IN_RECIPIENT;
                account.data[at..at + 8].copy_from_slice(&0u64.to_le_bytes());
            }
            stopped.svm.set_account(key, account).unwrap();
            by_hand(&fresh, &key, &state, true, 1_000_000, 1_000_000)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
        }
        let pool = MODULE
            .open(&Candidate::account(key), &stopped.chain())
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        for (input, buy) in [(pair.quote.mint, true), (pair.base.mint, false)] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert!(
                    matches!(
                        quote(&stopped, &*pool, &input, 1_000_000, mode, Walk::WIDEST),
                        Err(Refusal::Inactive(_))
                    ),
                    "{name}: {input} {mode:?}"
                );
                let req = request(&stopped, &*pool, &input, 1_000_000, 1, mode);
                assert!(
                    pool.leg(&req, &stopped.chain(), &stopped.clock()).is_err(),
                    "{name}"
                );
            }
            let why = by_hand(&stopped, &key, &state, buy, 1_000_000, 1_000_000).unwrap_err();
            // The empty pool's vaults are closed: the program finds them
            // owned by no token program.
            let by_the_program = if name == EMPTY {
                refused_with(&why, ILLEGAL_OWNER)
            } else {
                refused_by_the_program(&why)
            };
            assert!(by_the_program, "{name}: {why}");
            refused += 1;
        }
    }
    assert_eq!(refused, 12, "stopped pools refused by both, each way");
}

/// **The module registers beside the others**, and a pool's account is
/// told for what it is by this module alone.
#[test]
fn the_module_registers_beside_the_others() {
    let registry = dad_venue::Registry::new([
        &MODULE as &'static dyn Venue,
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_pumpswap::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
        &dad_venue_raydium_v4::MODULE,
    ])
    .unwrap();
    let (_, case, _) = recorded("gavel-deep").remove(0);
    let key = pool_of(&case);
    let account = &case.accounts[&key];
    let roles: Vec<(Address, Role)> = registry
        .roles(&account.owner, &account.data)
        .map(|(venue, role)| (venue.info().program, role))
        .collect();
    assert_eq!(roles, [(PROGRAM, Role::Pool)]);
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
    assert_eq!(images, 24, "images held to the chain's");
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

/// **What each recorded pool says before it is opened** holds against
/// the pool opened from it, and the spot answer against its quotes, on
/// every case and on every pool as a swap of a hundredth of a reserve
/// leaves it, with its order in the window.
#[test]
fn the_bytes_and_the_spot_answer_hold_on_every_case() {
    let mut held_all = 0;
    let amounts = [1, 1_000, 1_000_000, 1_000_000_000, 100_000_000_000];
    for (name, case, fresh) in recorded(CASES) {
        let mut states = vec![fresh.clone()];
        if name != EMPTY {
            let pool = open(&fresh, &case);
            let pair = pool.pair();
            let amm = *typed(&fresh, &case).amm();
            for (first, reserve) in [(pair.quote.mint, amm.quote), (pair.base.mint, amm.base)] {
                let mut moved = fresh.clone();
                held(
                    &name,
                    &case,
                    &mut moved,
                    &first,
                    (reserve / 100).max(1),
                    Mode::ExactIn,
                );
                states.push(moved);
            }
        }
        for bench in states {
            let pool = open(&bench, &case);
            let chain = bench.chain();
            let clock = bench.clock();
            check::bytes(&MODULE, &*pool, &chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {why}"));
            let pair = pool.pair();
            for input in [pair.quote.mint, pair.base.mint] {
                check::spot(&*pool, &input, &amounts, Walk::WIDEST, &chain, &clock)
                    .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
            }
            held_all += 1;
        }
    }
    assert_eq!(held_all, 16, "states held");
}
