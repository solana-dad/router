//! **What the PumpSwap decoder reads of a swap its program ran is what
//! the module quoted, to the atom.**
//!
//! On every recorded pool (migrated and not, quoted in SOL, in USDC and in
//! a token, a mayhem coin, coins that pay cashback, pools of earlier
//! layouts, SOL as the base), the module quotes and builds buys of two
//! spends, a sale of part of what a buy bought, and buys that pin the
//! coins they want, and the program runs each with no slippage. The
//! transaction is read back as the chain ran it ([`decode::run`]) and the
//! decoder reads it alone. Each is held to:
//!
//! - one leg, of the program's own call, by the trader, on the pool,
//!   which says the pool's base is the mint it prices: its input what left
//!   the trader's account of that mint and its output what reached its
//!   account of the other, as the token balances say, each what the quote
//!   said (a buy that spends an exact amount leaves an atom of it with the
//!   trader where the program rounds it so), each with the trader's
//!   account and the decimals of its mint;
//! - its fees, together, the fee the quote states: the liquidity
//!   providers', the protocol's, and the coin creator's, which a coin that
//!   pays cashback credits to the trader's own account instead;
//! - no reserves after it: the program's event states the pool's vaults
//!   before the swap;
//! - one trade of the trader, of the pool's base, with the two amounts.
//!
//! A swap the module has no quote or leg for (a side too thin for the
//! amount, a coin the pool cannot pay) is not run: the count of those read
//! back is held.

use std::sync::Arc;

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_conformance::Case;
use dad_decode::{Address, Decode, Decoders, Direction, Part, Scratch, TxBuf};
use dad_venue::{Candidate, LegReq, Mode, Pool, Role, Venue, Walk};
use dad_venue_pumpswap::decode::DECODER;
use dad_venue_pumpswap::{program, MODULE};

const CASES: &str = "pumpswap-";

/// What a buy spends, in atoms of the pool's quote.
const SPENDS: [u64; 2] = [1_000_000, 100_000_000];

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
/// reached the trader, and the fee the quote states.
struct Want {
    input: Address,
    paid: u64,
    output: Address,
    got: u64,
    fee: u64,
}

/// **What the decoder reads of `buf` is `want`, to the atom**, and what
/// the trader's balances say.
fn holds(bench: &Bench, pool: &dyn Pool, buf: &TxBuf, want: &Want, what: &str) {
    let view = buf.view();
    let tx = view.tx();
    assert!(tx.ok, "{what}: the transaction ran");
    let pair = pool.pair();
    // The pool's quote is the build's: the trade is of the pool's base.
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
    assert_eq!(
        (leg.program, leg.trader, leg.pool, leg.base),
        (
            program::PROGRAM,
            bench.trader,
            Some(pool.key()),
            Some(pair.base.mint)
        ),
        "{what}: the program, the trader, the pool, its base"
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
        leg.fees.iter().all(|f| f.mint == pair.quote.mint),
        "{what}: the fees are in the quote"
    );
    assert_eq!(leg.reserves_after, None, "{what}: no reserves after");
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

/// **A buy of each spend reads back as the quote**: what left the trader
/// (the spend, less what the program's rounding leaves with it), the
/// coins, the fee.
#[test]
fn a_buy_reads_back_as_the_module_quoted_it() {
    let mut read = 0;
    for (name, case, fresh) in recorded(CASES) {
        for spend in SPENDS {
            let mut bench = fresh.clone();
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let what = format!("{name}: a buy of {spend}");
            let Ok(q) = quote(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            ) else {
                continue;
            };
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                q.amount,
                Mode::ExactIn,
            );
            let Some(buf) = run(&mut bench, &*pool, &req) else {
                continue;
            };
            let paid = u64::try_from(-moved(&buf, &bench.trader, &pair.quote.mint)).unwrap();
            assert!(paid <= spend && spend - paid <= 1, "{what}: paid {paid}");
            holds(
                &bench,
                &*pool,
                &buf,
                &Want {
                    input: pair.quote.mint,
                    paid,
                    output: pair.base.mint,
                    got: q.amount,
                    fee: q.fee_amount,
                },
                &what,
            );
            read += 1;
        }
    }
    assert_eq!(read, 24, "buys read back");
}

/// **A sale reads back as the quote**: what it sold, what it was paid,
/// the fee. A buy first, so the trader holds the coin.
#[test]
fn a_sale_reads_back_as_the_module_quoted_it() {
    let mut read = 0;
    for (name, case, fresh) in recorded(CASES) {
        let mut bench = fresh.clone();
        let pool = open(&bench, &case);
        let pair = pool.pair();
        let Ok(q) = quote(
            &bench,
            &*pool,
            &pair.quote.mint,
            SPENDS[1],
            Mode::ExactIn,
            Walk::WIDEST,
        ) else {
            continue;
        };
        let req = request(
            &bench,
            &*pool,
            &pair.quote.mint,
            SPENDS[1],
            q.amount,
            Mode::ExactIn,
        );
        if run(&mut bench, &*pool, &req).is_none() {
            continue;
        }
        let part = q.amount / 3;
        let pool = open(&bench, &case);
        let what = format!("{name}: a sale of {part}");
        let Ok(q) = quote(
            &bench,
            &*pool,
            &pair.base.mint,
            part,
            Mode::ExactIn,
            Walk::WIDEST,
        ) else {
            continue;
        };
        let req = request(
            &bench,
            &*pool,
            &pair.base.mint,
            part,
            q.amount,
            Mode::ExactIn,
        );
        let Some(buf) = run(&mut bench, &*pool, &req) else {
            continue;
        };
        holds(
            &bench,
            &*pool,
            &buf,
            &Want {
                input: pair.base.mint,
                paid: part,
                output: pair.quote.mint,
                got: q.amount,
                fee: q.fee_amount,
            },
            &what,
        );
        read += 1;
    }
    assert_eq!(read, 11, "sales read back");
}

/// **A buy that pins its coins reads back as the quote**: the coins
/// pinned, what the quote said it takes, the fee.
#[test]
fn a_pinned_buy_reads_back_as_the_module_quoted_it() {
    let mut read = 0;
    for (name, case, fresh) in recorded(CASES) {
        let mut bench = fresh.clone();
        let pool = open(&bench, &case);
        let pair = pool.pair();
        let what = format!("{name}: the coins of about {}, pinned", SPENDS[0]);
        let Ok(reference) = quote(
            &bench,
            &*pool,
            &pair.quote.mint,
            SPENDS[0],
            Mode::ExactIn,
            Walk::WIDEST,
        ) else {
            continue;
        };
        let want = reference.amount / 2;
        let Ok(q) = quote(
            &bench,
            &*pool,
            &pair.quote.mint,
            want,
            Mode::ExactOut,
            Walk::WIDEST,
        ) else {
            continue;
        };
        let req = request(
            &bench,
            &*pool,
            &pair.quote.mint,
            q.amount,
            want,
            Mode::ExactOut,
        );
        let Some(buf) = run(&mut bench, &*pool, &req) else {
            continue;
        };
        holds(
            &bench,
            &*pool,
            &buf,
            &Want {
                input: pair.quote.mint,
                paid: q.amount,
                output: pair.base.mint,
                got: want,
                fee: q.fee_amount,
            },
            &what,
        );
        read += 1;
    }
    assert_eq!(read, 12, "pinned buys read back");
}
