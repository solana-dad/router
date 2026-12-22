//! **What the MetaDAO decoder reads of a swap its program ran is what the
//! module quoted, to the atom.**
//!
//! On every recorded pool that holds something, the module quotes and builds
//! swaps of three amounts each way, and the program runs each with no
//! slippage.
//! The transaction is read back as the chain ran it ([`decode::run`]) and
//! the decoder reads it alone, with its log lines and without them, the same
//! both ways: one leg of the program's own call, by the trader, on the
//! DAO's pool, its sides what the quote said, its fee the fee the quote
//! states; one trade of the trader.

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_decode::{Decode, Decoded, Decoders, Part, Scratch, TxBuf};
use dad_venue::{Address, Candidate, Mode, Role, Venue, Walk};
use dad_venue_metadao::decode::DECODER;
use dad_venue_metadao::program::PROGRAM;
use dad_venue_metadao::MODULE;

const CASES: &str = "metadao-";
/// The quote every recorded DAO trades its token against: USDC.
static QUOTES: [Address; 1] = [Address::from_str_const(
    "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
)];
const AMOUNTS: [u64; 3] = [1_000_000, 100_000_000, 10_000_000_000];

fn read(buf: &TxBuf, quotes: &'static [Address], check: impl FnOnce(&Decoded)) {
    let view = buf.view();
    let tx = view.tx();
    assert!(tx.ok, "the transaction ran");
    let decoders = Decoders::new([&DECODER as &dyn Decode])
        .unwrap()
        .with_quotes(quotes);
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
            .expect("a DAO");
        let pool = MODULE
            .open(&Candidate::account(*key), &fresh.chain())
            .unwrap();
        let (coin, paid) = (pool.pair().base, pool.pair().quote);
        for (input, output) in [(paid, coin), (coin, paid)] {
            for amount in AMOUNTS {
                let what = format!("{name}: {amount} of {}", input.mint);
                let mut bench: Bench = fresh.clone();
                let mode = Mode::ExactIn;
                let q = quote(&bench, &*pool, &input.mint, amount, mode, Walk::WIDEST);
                let Ok(q) = q else {
                    continue;
                };
                let (given, received) = (amount, q.amount);
                let trader = bench.trader;
                if !input.native {
                    bench
                        .fund(&trader, &input.mint, &input.token_program, given)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                }
                let req = request(&bench, &*pool, &input.mint, given, received, mode);
                let leg = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
                let buf = decode::run(&mut bench, &leg).unwrap_or_else(|why| panic!("{why}"));
                let swap = buf.calls.last().expect("the swap is the last instruction");
                let mut bare = buf.clone();
                bare.logs = None;
                for buf in [&buf, &bare] {
                    read(buf, &QUOTES, |d: &Decoded| {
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
                            (input.mint, given, output.mint, received),
                            "{what}"
                        );
                        assert!(l.fees.iter().all(|f| f.mint == input.mint), "{what}");
                        let fees: u64 = l.fees.iter().map(|f| f.atoms).sum();
                        assert_eq!(fees, q.fee_amount, "{what}: the fees");
                        assert!(d.launches().is_empty(), "{what}");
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
    assert_eq!(read_back, 46, "trades read back");
}
