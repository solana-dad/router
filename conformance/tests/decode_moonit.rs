//! **What the Moonit decoder reads of a trade its program ran is what the
//! module quoted, to the atom.**
//!
//! On every recorded curve (a constant product, a line, a flat curve, one
//! near its threshold, one young, one under its anti-snipe window), the
//! module quotes and builds a buy and a sale, with its input pinned and
//! with its output pinned, of three amounts, and the program runs each
//! with no slippage.
//! The transaction is read back as the chain ran it ([`decode::run`]) and
//! the decoder reads it alone. Each is held to:
//!
//! - one leg, of the program's own call, by the trader, on the curve, its
//!   base the coin: its input what left the trader and its output what
//!   reached it, each what the quote said, the coin's as the token
//!   balances say;
//! - its fees in SOL, together the fee the quote states;
//! - no reserves after it, and the curve's trade beside it;
//! - one trade of the trader, of the coin.
//!
//! A trade the module has no quote or leg for (a curve complete or not
//! trading yet, a side too thin, a line's trade it does not price) is not
//! run: the count of those read back is held.

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_conformance::Case;
use dad_decode::{Address, Decode, Decoders, Launch, Part, Scratch, TxBuf};
use dad_venue::{Candidate, LegReq, Mode, Pool, Role, Venue, Walk};
use dad_venue_moonit::decode::DECODER;
use dad_venue_moonit::{program, MODULE};
use std::sync::Arc;

const CASES: &str = "moonit-";

/// The amounts each curve is asked for, each way and in each mode.
const AMOUNTS: [u64; 3] = [1_000_000, 100_000_000, 10_000_000_000];

/// The case's pools.
fn pools_of(case: &Case) -> Vec<Address> {
    let info = MODULE.info();
    case.accounts
        .iter()
        .filter(|(_, a)| info.role(&a.owner, &a.data) == Some(Role::Pool))
        .map(|(key, _)| *key)
        .collect()
}

fn open(bench: &Bench, key: &Address) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(*key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// **Builds `req`'s leg on `bench`**, the trader first given the coins a
/// sale takes at most. `None` where the module builds no leg.
fn leg(bench: &mut Bench, pool: &dyn Pool, req: &LegReq) -> Option<dad_venue::Leg> {
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
    let trader = bench.trader;
    // A buy is paid in the trader's own lamports, which the bench gives it.
    if !side.native {
        bench
            .fund(&trader, &side.mint, &side.token_program, req.max_in())
            .unwrap_or_else(|why| panic!("funding the trader: {why}"));
    }
    pool.leg(req, &bench.chain(), &bench.clock()).ok()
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

/// Reads `buf` with the decoder alone, priced in `quote`.
fn read(buf: &TxBuf, quote: Address, check: impl FnOnce(&dad_decode::Decoded)) {
    let view = buf.view();
    let tx = view.tx();
    assert!(tx.ok, "the transaction ran");
    let quotes: &'static [Address] = Box::leak(Box::new([quote]));
    let decoders = Decoders::new([&DECODER as &dyn Decode])
        .unwrap()
        .with_quotes(quotes);
    let mut scratch = Scratch::default();
    let d = decoders.decode(&tx, &mut scratch);
    assert_eq!(d.undecoded(), [], "every call read");
    check(d);
}

/// **A swap each way, its input pinned and its output pinned, reads back
/// as the module quoted it**: what left the trader, what reached it, the
/// fees of the input, no reserves after it, the trader's trade.
#[test]
fn a_swap_reads_back_as_the_module_quoted_it() {
    let mut read_back = 0;
    for (name, case, fresh) in recorded(CASES) {
        for key in pools_of(&case) {
            let pair = open(&fresh, &key).pair();
            let (a, b) = (pair.base.mint, pair.quote.mint);
            for (input, output) in [(a, b), (b, a)] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for pinned in AMOUNTS {
                        let mut bench = fresh.clone();
                        let pool = open(&bench, &key);
                        let what =
                            format!("{name}: {input} for {output}, {pinned} pinned ({mode:?})");
                        let Ok(q) = quote(&bench, &*pool, &input, pinned, mode, Walk::WIDEST)
                        else {
                            continue;
                        };
                        let (paid, got) = match mode {
                            Mode::ExactIn => (pinned, q.amount),
                            _ => (q.amount, pinned),
                        };
                        if paid == 0 || got == 0 {
                            continue;
                        }
                        let req = request(&bench, &*pool, &input, paid, got, mode);
                        let Some(leg) = leg(&mut bench, &*pool, &req) else {
                            continue;
                        };
                        let buf =
                            decode::run(&mut bench, &leg).unwrap_or_else(|why| panic!("{why}"));
                        let trader = bench.trader;
                        let coin = pair.base.mint;
                        let coins = if input == coin {
                            -i128::from(paid)
                        } else {
                            i128::from(got)
                        };
                        assert_eq!(moved(&buf, &trader, &coin), coins, "{what}");
                        read(&buf, output, |d| {
                            let [l] = d.legs() else {
                                panic!("{what}: one leg, read {:?}", d.legs());
                            };
                            let swap = buf.calls.last().expect("the swap is the last instruction");
                            assert_eq!(
                                (l.at.outer, l.at.inner),
                                (swap.outer, None),
                                "{what}: the swap's own call"
                            );
                            assert_eq!(
                                (l.program, l.trader, l.pool, l.base),
                                (program::PROGRAM, trader, Some(key), Some(coin)),
                                "{what}"
                            );
                            for (side, mint, atoms) in
                                [(&l.input, input, paid), (&l.output, output, got)]
                            {
                                assert_eq!((side.mint, side.atoms), (mint, atoms), "{what}");
                                assert!(side.account.is_some(), "{what}: the trader's account");
                            }
                            assert!(
                                l.fees.iter().all(|f| f.mint == pair.quote.mint),
                                "{what}: the fees in SOL"
                            );
                            let fee: u64 = l.fees.iter().map(|f| f.atoms).sum();
                            assert_eq!(fee, q.fee_amount, "{what}: the fee the quote states");
                            assert_eq!(l.reserves_after, None, "{what}");
                            assert!(
                                matches!(d.launches(), [Launch::Trade(t)] if t.mint == coin),
                                "{what}: the curve's trade"
                            );
                            let [t] = d.trades() else {
                                panic!("{what}: one trade, read {:?}", d.trades());
                            };
                            assert_eq!(
                                (t.wallet, t.part),
                                (trader, Part::Whole),
                                "{what}: the trader's trade"
                            );
                        });
                        read_back += 1;
                    }
                }
            }
        }
    }
    assert_eq!(read_back, 59, "trades read back");
}
