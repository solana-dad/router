//! **What the Meteora DLMM decoder reads of a swap its program ran is what
//! the module quoted, to the atom.**
//!
//! On every recorded pair (quoted in SOL and in USDC, stable and volatile,
//! that takes its fee of the input or always in Y, with limit orders, of
//! Token-2022 mints that withhold a fee on a transfer), the module quotes
//! and builds a swap each way, with its input pinned and with its output
//! pinned, and the program runs each with no slippage. The transaction is
//! read back as the chain ran it ([`decode::run`]) and the decoder reads it
//! alone. Each is held to:
//!
//! - one leg, of the program's own call, by the trader, on the pair, X its
//!   base: its input what left the trader's account of that mint and its
//!   output what reached its account of the other, as the token balances
//!   say, each what the quote said, with the decimals of its mint and the
//!   trader's account;
//! - its fees, together, the fee the quote states, in the mint the quote
//!   states it in;
//! - no reserves after it.
//!
//! A swap the module has no quote or leg for is not run: the count of those
//! read back is held.

use std::sync::Arc;

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_conformance::Case;
use dad_decode::{Address, Decode, Decoders, Scratch, TxBuf};
use dad_venue::{Candidate, LegReq, Mode, Pool, Role, Venue, Walk};
use dad_venue_meteora_dlmm::decode::DECODER;
use dad_venue_meteora_dlmm::{program, MODULE};

const CASES: &str = "meteora-dlmm-";

/// What a swap moves, as a part of the pair's side it pins.
const AMOUNTS: [u64; 2] = [1_000_000, 1_000_000_000];

/// The pairs of a case.
fn pools(case: &Case, bench: &Bench) -> Vec<Arc<dyn Pool>> {
    let info = MODULE.info();
    case.accounts
        .iter()
        .filter(|(_, a)| info.role(&a.owner, &a.data) == Some(Role::Pool))
        .map(|(key, _)| {
            MODULE
                .open(&Candidate::account(*key), &bench.chain())
                .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
        })
        .collect()
}

/// **Builds `req`'s leg on `bench`**, the trader first given what the leg
/// takes at most. `None` where the module builds no leg.
fn leg(bench: &mut Bench, pool: &dyn Pool, req: &LegReq) -> Option<dad_venue::Leg> {
    let side = pool.pair().side(&req.input).expect("a mint of the pair");
    let trader = bench.trader;
    bench
        .fund(&trader, &side.mint, &side.token_program, req.max_in())
        .unwrap_or_else(|why| panic!("funding the trader: {why}"));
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

/// **A swap each way, its input pinned and its output pinned, reads back
/// as the module quoted it**: what left the trader, what reached it, its
/// fee in its mint, no reserves after it.
#[test]
fn a_swap_reads_back_as_the_module_quoted_it() {
    let mut read_back = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let pair = pool.pair();
            let (x, y) = (pair.base.mint, pair.quote.mint);
            for (input, output) in [(x, y), (y, x)] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for pinned in AMOUNTS {
                        let mut bench = fresh.clone();
                        let what = format!("{name}: {input} for {output}, {pinned} ({mode:?})");
                        let Ok(q) = quote(&bench, &*pool, &input, pinned, mode, Walk::WIDEST)
                        else {
                            continue;
                        };
                        let (paid, got) = match mode {
                            Mode::ExactIn => (pinned, q.amount),
                            _ => (q.amount, pinned),
                        };
                        let req = request(&bench, &*pool, &input, paid, got, mode);
                        let Some(leg) = leg(&mut bench, &*pool, &req) else {
                            continue;
                        };
                        let Ok(buf) = decode::run(&mut bench, &leg) else {
                            continue;
                        };
                        if !buf.ok {
                            continue;
                        }
                        let trader = bench.trader;
                        assert_eq!(moved(&buf, &trader, &input), -i128::from(paid), "{what}");
                        assert_eq!(moved(&buf, &trader, &output), i128::from(got), "{what}");
                        let view = buf.view();
                        let tx = view.tx();
                        let decoders = Decoders::new([&DECODER as &dyn Decode]).unwrap();
                        let mut scratch = Scratch::default();
                        let d = decoders.decode(&tx, &mut scratch);
                        assert_eq!(d.undecoded(), [], "{what}: every call read");
                        let [l] = d.legs() else {
                            panic!("{what}: one leg, read {:?}", d.legs());
                        };
                        let swap = buf.calls.last().expect("the swap is the last instruction");
                        assert_eq!((l.at.outer, l.at.inner), (swap.outer, None), "{what}");
                        assert_eq!(
                            (l.program, l.trader, l.pool, l.base),
                            (program::PROGRAM, trader, Some(pool.key()), Some(x)),
                            "{what}"
                        );
                        for (side, mint, atoms) in
                            [(&l.input, input, paid), (&l.output, output, got)]
                        {
                            let stored = bench.account(&mint).expect("the mint");
                            let decimals = dad_token::mint::decimals(&stored.data).expect("a mint");
                            assert_eq!(
                                (side.mint, side.atoms, side.decimals),
                                (mint, atoms, Some(decimals)),
                                "{what}"
                            );
                            assert!(side.account.is_some(), "{what}: the trader's account");
                        }
                        let fee: u64 = l.fees.iter().map(|f| f.atoms).sum();
                        assert_eq!(fee, q.fee_amount, "{what}: the fee the quote states");
                        assert!(
                            l.fees.iter().all(|f| f.mint == q.fee_mint),
                            "{what}: the fee's mint"
                        );
                        assert_eq!(l.reserves_after, None, "{what}");
                        read_back += 1;
                    }
                }
            }
        }
    }
    println!("{read_back} swaps read back");
    assert!(read_back >= 40, "{read_back} swaps read back");
}
