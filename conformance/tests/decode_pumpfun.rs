//! **What the Pump.fun decoder reads of a trade its program ran is what
//! the module quoted, to the atom.**
//!
//! On every recorded curve that trades (quoted in SOL and in a token, a
//! mayhem coin, a coin that pays cashback, a curve with a creator rate of
//! its own, one near its last token), the module quotes and builds a buy
//! of each spend, sales of what the buy bought, and buys that pin the
//! tokens they want, and the program runs each with no slippage. The
//! transaction is read back as the chain ran it ([`decode::run`]) and the
//! decoder reads it alone. Each is held to:
//!
//! - one leg, of the program's own call, by the trader, on the curve: its
//!   input what the trader paid and its output what it received, as the
//!   quote said them, each with the trader's account and the decimals of
//!   its mint;
//! - its fees, together, the fee the quote states;
//! - its reserves after, and the curve's, the curve's account as the
//!   program left it, virtual and real;
//! - one trade of the trader, of the coin, the same two amounts.

use std::sync::Arc;

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_conformance::Case;
use dad_decode::walk::NATIVE_MINT;
use dad_decode::{Decode, Decoders, Direction, Launch, Part, Scratch, TxBuf};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Address, LegReq, Mode, Pool, Role, Venue, Walk};
use dad_venue_pumpfun::accounts::{BondingCurve, FeeClass, FeeConfig, Global};
use dad_venue_pumpfun::decode::{discriminator, TradeEvent, DECODER};
use dad_venue_pumpfun::{program, MODULE};

const CASES: &str = "pumpfun-";

/// What a buy spends, in atoms of the curve's quote.
const SPENDS: [u64; 5] = [1_000, 1_000_000, 10_000_000, 100_000_000, 1_000_000_000];

fn curve_of(case: &Case) -> (Address, Address) {
    let info = MODULE.info();
    for (curve, account) in &case.accounts {
        if info.role(&account.owner, &account.data) != Some(Role::Pool) {
            continue;
        }
        for mint in case.accounts.keys() {
            if program::bonding_curve(mint) == Some(*curve) {
                return (*curve, *mint);
            }
        }
    }
    panic!("a case with no curve and its mint");
}

fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let (_, mint) = curve_of(case);
    let found = MODULE.derive(&mint);
    MODULE
        .open(&found[0], &bench.chain())
        .unwrap_or_else(|refusal| panic!("{mint}: {refusal}"))
}

fn state(bench: &Bench, pool: &dyn Pool) -> BondingCurve {
    BondingCurve::decode(&bench.account(&pool.key()).unwrap().data).unwrap()
}

fn trading() -> Vec<(String, Case, Bench)> {
    recorded(CASES)
        .into_iter()
        .filter(|(_, case, bench)| !state(bench, &*open(bench, case)).complete)
        .collect()
}

/// A mint as the decoder names it: wrapped SOL is the native mint.
fn named(mint: &Address) -> Address {
    if *mint == WRAPPED_SOL_MINT {
        NATIVE_MINT
    } else {
        *mint
    }
}

/// **Runs `req` on the bench and reads the transaction back**: the trader
/// is first given what the leg takes at most, where it pays in a token.
fn run(bench: &mut Bench, pool: &dyn Pool, req: &LegReq) -> TxBuf {
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    if !side.native {
        let trader = bench.trader;
        bench
            .fund(&trader, &side.mint, &side.token_program, req.max_in())
            .unwrap_or_else(|why| panic!("funding the trader: {why}"));
    }
    let leg = pool
        .leg(req, &bench.chain(), &bench.clock())
        .unwrap_or_else(|decline| panic!("{decline}"));
    decode::run(bench, &leg).unwrap_or_else(|why| panic!("{why}"))
}

/// What a read-back holds a trade to: the mints and amounts that left and
/// reached the trader, and the fee the quote states.
struct Want {
    input: Address,
    paid: u64,
    output: Address,
    got: u64,
    fee: u64,
}

/// **What the decoder reads of `buf` is `want`, to the atom**, and the
/// curve's account as the program left it.
fn holds(bench: &Bench, pool: &dyn Pool, buf: &TxBuf, want: &Want, what: &str) {
    let view = buf.view();
    let tx = view.tx();
    assert!(tx.ok, "{what}: the transaction ran");
    static QUOTES: [Address; 1] = [NATIVE_MINT];
    let decoders = Decoders::new([&DECODER as &dyn Decode])
        .unwrap()
        .with_quotes(&QUOTES);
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
    assert_eq!(leg.program, program::PROGRAM, "{what}");
    assert_eq!(leg.trader, bench.trader, "{what}: the trader");
    assert_eq!(leg.pool, Some(pool.key()), "{what}: the curve");
    let pair = pool.pair();
    // The decimals of a mint, as its account on the bench says them.
    let decimals = |mint: &Address| {
        if *mint == WRAPPED_SOL_MINT {
            return 9;
        }
        let stored = bench.account(mint).expect("the mint is on the bench");
        dad_token::mint::decimals(&stored.data).expect("a mint")
    };
    for (side, mint, atoms, which) in [
        (&leg.input, want.input, want.paid, "paid"),
        (&leg.output, want.output, want.got, "got"),
    ] {
        assert_eq!(
            (side.mint, side.atoms, side.decimals),
            (named(&mint), atoms, Some(decimals(&mint))),
            "{what}: what the trader {which}"
        );
        assert!(side.account.is_some(), "{what}: the account it {which}");
    }
    let fees: u64 = leg.fees.iter().map(|f| f.atoms).sum();
    assert_eq!(fees, want.fee, "{what}: the fees against the quote's");
    // The trade's event: its rate is the protocol's, and the tax with it
    // where the trade paid one, in the coin's creation slot by a wallet
    // that is not its exempt creator; its last field is that tax, a part
    // of its fee.
    let event = tx
        .calls
        .iter()
        .find_map(|c| {
            (c.data.get(8..16) == Some(&discriminator::TRADE_EVENT[..]))
                .then(|| TradeEvent::read(&c.data[16..]))
                .flatten()
        })
        .unwrap_or_else(|| panic!("{what}: the trade's event"));
    let global = Global::decode(&bench.account(&program::GLOBAL).unwrap().data).unwrap();
    let config = bench.account(&program::FEE_CONFIG).unwrap();
    let row = FeeConfig::decode(&config.data)
        .unwrap()
        .row(FeeClass::of(&pair.quote.mint))
        .unwrap();
    let curve = state(bench, pool);
    let taxed = global.block0_tax_bps > 0
        && bench.clock().slot <= curve.created_at_slot
        && bench.trader != curve.tax_exempt_creator;
    let block0 = event
        .tail
        .and_then(|tail| tail.block0_fee)
        .unwrap_or_else(|| panic!("{what}: the event's last field"));
    assert_eq!(block0 > 0, taxed, "{what}: the tax {block0}");
    assert!(block0 <= event.fee, "{what}: the tax is a part of the fee");
    let protocol = if taxed {
        row.protocol + global.block0_tax_bps
    } else {
        row.protocol
    };
    assert_eq!(event.fee_basis_points, protocol, "{what}: the event's rate");
    let after = state(bench, pool);
    let real = [after.real_quote_reserves, after.real_token_reserves];
    let input_is_quote = want.input == pair.quote.mint;
    let reserves = if input_is_quote {
        real
    } else {
        [real[1], real[0]]
    };
    assert_eq!(
        leg.reserves_after,
        Some(reserves),
        "{what}: the reserves after, the curve's account's"
    );
    let [Launch::Trade(t)] = d.launches() else {
        panic!("{what}: one launch record, read {:?}", d.launches());
    };
    let r = t.reserves.expect("the curve's reserves");
    assert_eq!(
        (
            t.curve,
            t.mint,
            r.virtual_base,
            r.virtual_quote,
            r.real_base,
            r.real_quote
        ),
        (
            Some(pool.key()),
            pair.base.mint,
            after.virtual_token_reserves,
            after.virtual_quote_reserves,
            Some(after.real_token_reserves),
            Some(after.real_quote_reserves)
        ),
        "{what}: the curve after, its account's"
    );
    let [trade] = d.trades() else {
        panic!("{what}: one trade, read {:?}", d.trades());
    };
    let buy = input_is_quote;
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

/// **A buy of each spend reads back as the quote**: the spend, the tokens,
/// the fee. Where the program leaves an atom of the spend with the trader
/// (a curve quoted in a token), the leg pays what left the trader and the
/// fee is an atom less than the quote states.
#[test]
fn a_buy_reads_back_as_the_module_quoted_it() {
    let mut read = 0;
    for (name, case, fresh) in trading() {
        for spend in SPENDS {
            let mut bench = fresh.clone();
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let what = format!("{name}: a buy of {spend}");
            let q = quote(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|r| panic!("{what}: {r}"));
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                q.amount,
                Mode::ExactIn,
            );
            let buf = run(&mut bench, &*pool, &req);
            let left = if pair.quote.native {
                0
            } else {
                quote_left_with_the_trader(&buf, &bench, &pair.quote.mint)
            };
            holds(
                &bench,
                &*pool,
                &buf,
                &Want {
                    input: pair.quote.mint,
                    paid: spend - left,
                    output: pair.base.mint,
                    got: q.amount,
                    fee: q.fee_amount - left,
                },
                &what,
            );
            read += 1;
        }
    }
    assert_eq!(read, 55, "buys read back");
}

/// What of the spend the program left with the trader, of the quote's
/// tokens it funded: the funding less what left its account.
fn quote_left_with_the_trader(buf: &TxBuf, bench: &Bench, mint: &Address) -> u64 {
    let tokens = buf.tokens.as_ref().expect("the balances");
    let trader = bench.trader;
    let b = tokens
        .iter()
        .find(|b| b.mint == *mint && b.owner == Some(trader))
        .expect("the trader's account of the quote");
    b.after.unwrap_or(0)
}

/// **A sale reads back as the quote**: what it sold, what it was paid, the
/// fee. A buy first, so the trader holds the coin.
#[test]
fn a_sale_reads_back_as_the_module_quoted_it() {
    let mut read = 0;
    for (name, case, fresh) in trading() {
        let mut bench = fresh.clone();
        let pool = open(&bench, &case);
        let pair = pool.pair();
        let q = quote(
            &bench,
            &*pool,
            &pair.quote.mint,
            50_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap();
        let req = request(
            &bench,
            &*pool,
            &pair.quote.mint,
            50_000_000,
            q.amount,
            Mode::ExactIn,
        );
        run(&mut bench, &*pool, &req);
        let held = q.amount;
        for part in [held / 7, held / 3, held - held / 7 - held / 3] {
            let pool = open(&bench, &case);
            let what = format!("{name}: a sale of {part}");
            let q = quote(
                &bench,
                &*pool,
                &pair.base.mint,
                part,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|r| panic!("{what}: {r}"));
            let req = request(
                &bench,
                &*pool,
                &pair.base.mint,
                part,
                q.amount,
                Mode::ExactIn,
            );
            let buf = run(&mut bench, &*pool, &req);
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
    }
    assert_eq!(read, 33, "sales read back");
}

/// **A buy that pins its tokens reads back as the quote**: the tokens
/// pinned, what the quote said it takes, the fee.
#[test]
fn a_pinned_buy_reads_back_as_the_module_quoted_it() {
    let mut read = 0;
    for (name, case, fresh) in trading() {
        for spend in [1_000_000u64, 100_000_000] {
            let mut bench = fresh.clone();
            let pool = open(&bench, &case);
            let pair = pool.pair();
            let what = format!("{name}: the tokens of about {spend}, pinned");
            let reference = quote(
                &bench,
                &*pool,
                &pair.quote.mint,
                spend,
                Mode::ExactIn,
                Walk::WIDEST,
            )
            .unwrap_or_else(|r| panic!("{what}: {r}"));
            let want = reference.amount / 2;
            let q = quote(
                &bench,
                &*pool,
                &pair.quote.mint,
                want,
                Mode::ExactOut,
                Walk::WIDEST,
            )
            .unwrap_or_else(|r| panic!("{what}: {r}"));
            let req = request(
                &bench,
                &*pool,
                &pair.quote.mint,
                q.amount,
                want,
                Mode::ExactOut,
            );
            let buf = run(&mut bench, &*pool, &req);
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
    }
    assert_eq!(read, 22, "pinned buys read back");
}
