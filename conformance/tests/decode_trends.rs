//! **What the Trends decoder reads of a trade its program ran is what the
//! module quoted, to the atom.**
//!
//! On every recorded curve that trades, the module quotes and builds buys
//! and sales of three amounts, and the program runs each with no slippage.
//! The transaction is read back as the chain ran it ([`decode::run`]) and
//! the decoder reads it alone, with its log lines and without them (its
//! event is a call), the same both ways: one leg of the program's own call, by
//! the trader, on the curve, its sides what the quote said, its fees
//! together the fee the quote states; the curve's trade beside it; one trade of the trader.

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_decode::{Decode, Decoded, Decoders, Launch, Part, Scratch, TxBuf};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Address, Candidate, Mode, Role, Venue, Walk};
use dad_venue_trends::decode::DECODER;
use dad_venue_trends::program::PROGRAM;
use dad_venue_trends::MODULE;

const CASES: &str = "trends-";
const AMOUNTS: [u64; 3] = [1_000_000, 100_000_000, 10_000_000_000];

fn read(buf: &TxBuf, check: impl FnOnce(&Decoded)) {
    static QUOTES: [Address; 1] = [WRAPPED_SOL_MINT];
    let view = buf.view();
    let tx = view.tx();
    assert!(tx.ok, "the transaction ran");
    let decoders = Decoders::new([&DECODER as &dyn Decode])
        .unwrap()
        .with_quotes(&QUOTES);
    let mut scratch = Scratch::default();
    let d = decoders.decode(&tx, &mut scratch);
    assert_eq!(d.undecoded(), [], "every call read");
    check(d);
}

#[test]
fn a_swap_reads_back_as_the_module_quoted_it() {
    let mut read_back = 0;
    for (name, case, fresh) in recorded(CASES) {
        let info = MODULE.info();
        let (key, _) = case
            .accounts
            .iter()
            .find(|(_, a)| info.role(&a.owner, &a.data) == Some(Role::Pool))
            .expect("a curve");
        let pool = MODULE
            .open(&Candidate::account(*key), &fresh.chain())
            .unwrap();
        let (coin, sol) = (pool.pair().base, pool.pair().quote);
        for (input, output) in [(sol, coin), (coin, sol)] {
            for amount in AMOUNTS {
                let what = format!("{name}: {amount} of {}", input.mint);
                let mut bench: Bench = fresh.clone();
                let Ok(q) = quote(
                    &bench,
                    &*pool,
                    &input.mint,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) else {
                    continue;
                };
                let trader = bench.trader;
                if !input.native {
                    bench
                        .fund(&trader, &input.mint, &input.token_program, amount)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                }
                let req = request(&bench, &*pool, &input.mint, amount, q.amount, Mode::ExactIn);
                let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                let buf = decode::run(&mut bench, &leg).unwrap_or_else(|why| panic!("{why}"));
                let swap = buf.calls.last().expect("the swap is the last instruction");
                let mut bare = buf.clone();
                bare.logs = None;
                for buf in [&buf, &bare] {
                    read(buf, |d| {
                        let [l] = d.legs() else {
                            panic!("{what}: one leg, read {:?}", d.legs());
                        };
                        assert_eq!((l.at.outer, l.at.inner), (swap.outer, None), "{what}");
                        assert_eq!(
                            (l.program, l.trader, l.pool, l.base),
                            (PROGRAM, trader, Some(*key), Some(coin.mint)),
                            "{what}"
                        );
                        assert_eq!(
                            (l.input.mint, l.input.atoms, l.output.mint, l.output.atoms),
                            (input.mint, amount, output.mint, q.amount),
                            "{what}"
                        );
                        assert!(l.fees.iter().all(|f| f.mint == sol.mint), "{what}");
                        let fees: u64 = l.fees.iter().map(|f| f.atoms).sum();
                        assert_eq!(fees, q.fee_amount, "{what}: the fees");
                        assert!(
                            matches!(d.launches(), [Launch::Trade(t)] if t.mint == coin.mint),
                            "{what}: the curve's trade"
                        );
                        let [t] = d.trades() else {
                            panic!("{what}: one trade, read {:?}", d.trades());
                        };
                        assert_eq!((t.wallet, t.part), (trader, Part::Whole), "{what}");
                    });
                    read_back += 1;
                }
            }
        }
    }
    assert_eq!(read_back, 30, "trades read back");
}
