//! **What the DAMM v2 decoder reads of a swap its program ran is what the
//! module quoted, to the atom.**
//!
//! On every recorded pool (each of the three fee modes, flat fees up to
//! 99%, schedules, dynamic fees, the rate limiter, a mint that withholds a
//! transfer fee), the module quotes and builds a swap each way with its
//! input pinned, at the largest size of a ladder the pool prices, and one
//! each way with its output pinned, and the program runs each with no
//! slippage. The transaction is read back as the chain ran it
//! ([`decode::run`]) and the decoder reads it alone. Each is held to:
//!
//! - one leg, of the program's own call, by the trader, on the pool, which
//!   says the pool's token a is the mint it prices: its input what left
//!   the trader's account and its output what reached its account of the
//!   other mint, as the token balances say, each what the quote said
//!   (on the mint that withholds, what the withholding leaves), each with
//!   the trader's account and the decimals of its mint;
//! - its fees, together, the fee the quote states, in the quote's mint;
//! - its reserves after, the amounts the pool's account tracks once the
//!   program has run the swap, of the input's mint and of the output's;
//! - one trade of the trader, of the pool's token a, with the two amounts.
//!
//! A swap the module has no quote or leg for (inside the rate limiter's
//! window, a side too thin) is not run: the count of those read back is
//! held.

use std::sync::Arc;

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_conformance::Case;
use dad_decode::{Address, Decode, Decoders, Direction, Part, Scratch, TxBuf};
use dad_venue::{Candidate, LegReq, Mode, Pool, Role, Venue, Walk};
use dad_venue_meteora_damm_v2::accounts::PoolState;
use dad_venue_meteora_damm_v2::decode::DECODER;
use dad_venue_meteora_damm_v2::{program, MODULE};

const CASES: &str = "meteora-damm-v2-";

/// The sizes a swap with its input pinned is tried at, the largest the
/// pool prices first.
const LADDER: [u64; 4] = [1_000_000_000, 10_000_000, 1_000_000, 100_000];

/// The case's pool.
fn pool_of(case: &Case) -> Address {
    let info = MODULE.info();
    let mut pools = case
        .accounts
        .iter()
        .filter(|(_, a)| info.role(&a.owner, &a.data) == Some(Role::Pool))
        .map(|(key, _)| *key);
    pools.next().expect("a case with no pool")
}

fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The pool's account on the bench, as the module reads it.
fn state(bench: &Bench, key: &Address) -> PoolState {
    PoolState::decode(&bench.account(key).expect("the pool").data).expect("a pool")
}

/// **Runs `req` on the bench and reads the transaction back**: the trader
/// is first given what the leg takes at most. `None` where the module
/// builds no leg.
fn run(bench: &mut Bench, pool: &dyn Pool, req: &LegReq) -> Option<TxBuf> {
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    let trader = bench.trader;
    bench
        .fund(&trader, &side.mint, &side.token_program, req.max_in())
        .unwrap_or_else(|why| panic!("funding the trader: {why}"));
    let leg = pool.leg(req, &bench.chain(), &bench.clock()).ok()?;
    Some(decode::run(bench, &leg).unwrap_or_else(|why| panic!("{why}")))
}

/// What the trader's accounts of `mint` lost (`< 0`) or gained in `buf`,
/// as its token balances say.
fn moved(buf: &TxBuf, trader: &Address, mint: &Address) -> i128 {
    buf.tokens
        .as_ref()
        .expect("the balances")
        .iter()
        .filter(|b| b.mint == *mint && b.owner == Some(*trader))
        .map(|b| i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0)))
        .sum()
}

/// What a read-back holds a swap to: the mints and amounts that left and
/// reached the trader, and the fee the quote states with its mint.
struct Want {
    input: Address,
    paid: u64,
    output: Address,
    got: u64,
    fee: u64,
    fee_mint: Address,
}

/// **What the decoder reads of `buf` is `want`, to the atom**, what the
/// trader's balances say, and the reserves after it what the pool's
/// account tracks on the bench once the swap has run.
fn holds(bench: &Bench, pool: &dyn Pool, buf: &TxBuf, want: &Want, what: &str) {
    let view = buf.view();
    let tx = view.tx();
    assert!(tx.ok, "{what}: the transaction ran");
    let pair = pool.pair();
    // The pool's token b is the build's quote: the trade is of token a.
    let quotes: &'static [Address] = Box::leak(Box::new([pair.quote.mint]));
    let decoders = Decoders::new([&DECODER as &dyn Decode])
        .unwrap()
        .with_quotes(quotes);
    let mut scratch = Scratch::default();
    let d = decoders.decode(&tx, &mut scratch);
    assert_eq!(d.undecoded(), [], "{what}: every call read");
    let [leg] = d.legs() else {
        panic!("{what}: one leg, read {:?}", d.legs());
    };
    let swap = tx.calls.last().expect("the swap is the last instruction");
    assert_eq!(
        (leg.at.outer, leg.at.inner),
        (swap.outer, None),
        "{what}: the swap's own call"
    );
    let after = state(bench, &pool.key());
    assert_eq!(
        (leg.program, leg.trader, leg.pool, leg.base),
        (
            program::PROGRAM,
            bench.trader,
            Some(pool.key()),
            Some(after.token_a_mint)
        ),
        "{what}: the program, the trader, the pool, its token a"
    );
    let decimals = |mint: &Address| {
        let stored = bench.account(mint).expect("the mint is on the bench");
        dad_token::mint::decimals(&stored.data).expect("a mint")
    };
    for (side, mint, atoms, sign, which) in [
        (&leg.input, want.input, want.paid, -1, "paid"),
        (&leg.output, want.output, want.got, 1, "got"),
    ] {
        assert_eq!(
            (side.mint, side.atoms, side.decimals),
            (mint, atoms, Some(decimals(&mint))),
            "{what}: what the trader {which}"
        );
        assert_eq!(
            moved(buf, &bench.trader, &mint),
            sign * i128::from(atoms),
            "{what}: what the trader {which}, as its balances say"
        );
        assert!(side.account.is_some(), "{what}: the account it {which}");
    }
    let fees: u64 = leg.fees.iter().map(|f| f.atoms).sum();
    assert_eq!(fees, want.fee, "{what}: the fees against the quote's");
    assert!(
        leg.fees.iter().all(|f| f.mint == want.fee_mint),
        "{what}: the fees are in the quote's mint"
    );
    // What the pool tracks once the program has run the swap.
    let tracked = |mint: &Address| {
        if *mint == after.token_a_mint {
            after.token_a_amount
        } else {
            after.token_b_amount
        }
    };
    assert_eq!(
        leg.reserves_after,
        Some([tracked(&want.input), tracked(&want.output)]),
        "{what}: the reserves after, as the pool's account tracks them"
    );
    let [trade] = d.trades() else {
        panic!("{what}: one trade, read {:?}", d.trades());
    };
    let buy = want.input == pair.quote.mint;
    assert_eq!(
        (
            trade.wallet,
            trade.direction,
            trade.part,
            trade.base.mint,
            trade.base.atoms,
            trade.quote.atoms
        ),
        (
            bench.trader,
            if buy { Direction::Buy } else { Direction::Sell },
            Part::Whole,
            pair.base.mint,
            if buy { want.got } else { want.paid },
            if buy { want.paid } else { want.got }
        ),
        "{what}: the trader's trade"
    );
}

/// **A swap with its input pinned reads back as the quote**, each way:
/// what left the trader, what reached it, the fee, the pool after.
#[test]
fn a_swap_reads_back_as_the_module_quoted_it() {
    let mut read = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, output) in [
            (pair.quote.mint, pair.base.mint),
            (pair.base.mint, pair.quote.mint),
        ] {
            let Some((amount, q)) = LADDER.into_iter().find_map(|amount| {
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .ok()
                    .map(|q| (amount, q))
            }) else {
                continue;
            };
            let what = format!("{name}: {amount} of {input}");
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, amount, q.amount, Mode::ExactIn);
            let Some(buf) = run(&mut bench, &*pool, &req) else {
                continue;
            };
            holds(
                &bench,
                &*pool,
                &buf,
                &Want {
                    input,
                    paid: amount,
                    output,
                    got: q.amount,
                    fee: q.fee_amount,
                    fee_mint: q.fee_mint,
                },
                &what,
            );
            read += 1;
        }
    }
    assert_eq!(read, 31, "swaps read back");
}

/// **A swap with its output pinned reads back as the quote**, each way:
/// the output pinned, what the quote said it takes, the fee, the pool
/// after.
#[test]
fn a_pinned_swap_reads_back_as_the_module_quoted_it() {
    let mut read = 0;
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, &case);
        let pair = pool.pair();
        for (input, output) in [
            (pair.quote.mint, pair.base.mint),
            (pair.base.mint, pair.quote.mint),
        ] {
            let Some(reference) = LADDER.into_iter().find_map(|amount| {
                quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).ok()
            }) else {
                continue;
            };
            let want = reference.amount / 2;
            let Ok(q) = quote(&fresh, &*pool, &input, want, Mode::ExactOut, Walk::WIDEST) else {
                continue;
            };
            let what = format!("{name}: {want} of {output}, pinned");
            let mut bench = fresh.clone();
            let req = request(&bench, &*pool, &input, q.amount, want, Mode::ExactOut);
            let Some(buf) = run(&mut bench, &*pool, &req) else {
                continue;
            };
            holds(
                &bench,
                &*pool,
                &buf,
                &Want {
                    input,
                    paid: q.amount,
                    output,
                    got: want,
                    fee: q.fee_amount,
                    fee_mint: q.fee_mint,
                },
                &what,
            );
            read += 1;
        }
    }
    assert_eq!(read, 31, "pinned swaps read back");
}
