//! **What the Raydium CLMM decoder reads of a swap its program ran is what
//! the module quoted, to the atom.**
//!
//! On every recorded pool (quoted in SOL and in a dollar, with a fixed fee
//! and a dynamic one, one that takes its fee in token 0 whichever way it
//! swaps, and one of a Token-2022 mint), the module quotes and builds a
//! swap each way, with its input pinned and with its output pinned, at two
//! amounts, and the program runs each with no slippage. The transaction is
//! read back as the chain ran it ([`decode::run`]) and the decoder reads it
//! alone. Each is held to:
//!
//! - one leg, of the program's own call, by the trader, on the pool, which
//!   names no mint its pool prices over the other: its input what left the
//!   trader's account of that mint and its output what reached its account
//!   of the other, as the token balances say, each what the quote said,
//!   each with the trader's account and the decimals of its mint;
//! - its fee, the fee the quote states, in the mint the quote states it in,
//!   and none in the other;
//! - no reserves after it;
//! - one trade of the trader, of the two amounts.
//!
//! A swap the module has no quote or leg for (a side too thin for the
//! amount) is not run: the count of those read back is held.

use std::sync::Arc;

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_conformance::Case;
use dad_decode::{Address, Decode, Decoders, Part, Scratch, TxBuf};
use dad_venue::{Candidate, LegReq, Mode, Pool, Role, Venue, Walk};
use dad_venue_raydium_clmm::decode::DECODER;
use dad_venue_raydium_clmm::{program, MODULE};

const CASES: &str = "raydium-clmm-";

/// The amounts each pool is asked for, each way and in each mode.
const AMOUNTS: [u64; 2] = [100_000, 100_000_000];

/// The case's pools, opened by the module.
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
    let side = pool.pair().side(&req.input).expect("a mint of the pool");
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
/// fee in the mint the quote states it in, no reserves after it, the
/// trader's trade. Seen red on a decoder that books the input as the vault
/// received it (the Token-2022 case), and on one that puts the fee in the
/// input's mint whatever mint the event states it in (the pool that takes
/// it in token 0).
#[test]
fn a_swap_reads_back_as_the_module_quoted_it() {
    let mut read_back = 0;
    for (name, case, fresh) in recorded(CASES) {
        for pool in pools(&case, &fresh) {
            let pair = pool.pair();
            let mints = [pair.base.mint, pair.quote.mint];
            for (input, output) in [(mints[0], mints[1]), (mints[1], mints[0])] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for pinned in AMOUNTS {
                        let mut bench = fresh.clone();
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
                        let req = request(&bench, &*pool, &input, paid, got, mode);
                        let Some(leg) = leg(&mut bench, &*pool, &req) else {
                            continue;
                        };
                        let buf =
                            decode::run(&mut bench, &leg).unwrap_or_else(|why| panic!("{why}"));
                        let trader = bench.trader;
                        assert_eq!(moved(&buf, &trader, &input), -i128::from(paid), "{what}");
                        assert_eq!(moved(&buf, &trader, &output), i128::from(got), "{what}");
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
                                (program::PROGRAM, trader, Some(pool.key()), None),
                                "{what}"
                            );
                            for (side, mint, atoms) in
                                [(&l.input, input, paid), (&l.output, output, got)]
                            {
                                let stored = bench.account(&mint).expect("the mint");
                                let decimals =
                                    dad_token::mint::decimals(&stored.data).expect("a mint");
                                assert_eq!(
                                    (side.mint, side.atoms, side.decimals),
                                    (mint, atoms, Some(decimals)),
                                    "{what}"
                                );
                                assert!(side.account.is_some(), "{what}: the trader's account");
                            }
                            let fee_in = |mint: Address| -> u64 {
                                l.fees
                                    .iter()
                                    .filter(|f| f.mint == mint)
                                    .map(|f| f.atoms)
                                    .sum()
                            };
                            let other = if q.fee_mint == input { output } else { input };
                            assert_eq!(
                                (fee_in(q.fee_mint), fee_in(other)),
                                (q.fee_amount, 0),
                                "{what}: the fee the quote states, in its mint"
                            );
                            assert_eq!(l.reserves_after, None, "{what}");
                            let [t] = d.trades() else {
                                panic!("{what}: one trade, read {:?}", d.trades());
                            };
                            assert_eq!(
                                (t.wallet, t.part, t.base.mint, t.base.atoms, t.quote.atoms),
                                (trader, Part::Whole, input, paid, got),
                                "{what}: the trader's sale of its input for the build's quote"
                            );
                        });
                        read_back += 1;
                    }
                }
            }
        }
    }
    println!("swaps read back: {read_back}");
    assert!(read_back > 0, "swaps read back");
}
