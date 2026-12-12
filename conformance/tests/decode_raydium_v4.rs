//! **What the Raydium AMM v4 decoder reads of a swap its program ran is
//! what the module quoted, to the atom, and the reserves it says after the
//! swap are the pool's as the program left it.**
//!
//! On every recorded pool (deep and thin, with SOL as its coin and as its
//! pc, one that owes fees out of its vaults), the module quotes and builds
//! a swap each way, with its input pinned and with its output pinned, and
//! the program runs each with no slippage. The transaction is read back
//! as the chain ran it ([`decode::run`]) and the decoder reads it alone.
//! Each is held to:
//!
//! - one leg, of the program's own call, by the trader, on the pool, its
//!   base the pool's coin: its input what left the trader's account of that
//!   mint and its output what reached its account of the other, as the
//!   token balances say, each what the quote said, each with the trader's
//!   account and the decimals of its mint;
//! - no fees: the program states none;
//! - as its reserves after it, of its input's mint and of its output's,
//!   what the module reads of the pool the program left (its two vaults
//!   less what it owes out of them);
//! - one trade of the trader, of the two amounts.
//!
//! A swap the module has no quote or leg for (a side too thin for the
//! amount, a pool that does not swap) is not run: the count of those read
//! back is held.

use std::sync::Arc;

use dad_conformance::bench::Bench;
use dad_conformance::decode;
use dad_conformance::proof::{quote, recorded, request};
use dad_conformance::Case;
use dad_decode::{Address, Decode, Decoders, Part, Scratch, TxBuf};
use dad_venue::{Candidate, LegReq, Mode, Pool, Role, Venue, Walk};
use dad_venue_raydium_v4::accounts::AmmInfo;
use dad_venue_raydium_v4::decode::DECODER;
use dad_venue_raydium_v4::{program, V4Pool, MODULE};

const CASES: &str = "raydium-v4-";

/// What a swap moves of its input, as a part of what the pool prices on.
const PART: u64 = 1_000;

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

fn open(bench: &Bench, case: &Case) -> Option<Arc<dyn Pool>> {
    MODULE
        .open(&Candidate::account(pool_of(case)), &bench.chain())
        .ok()
}

/// The pool's coin and pc, as its account names them.
fn mints(bench: &Bench, case: &Case) -> [Address; 2] {
    let state = AmmInfo::decode(&bench.account(&pool_of(case)).expect("the pool").data)
        .expect("a pool's account");
    [state.coin_mint, state.pc_mint]
}

/// What the pool prices on of its coin and of its pc: its vaults less
/// what it owes out of them.
fn reserves(bench: &Bench, case: &Case) -> Option<[u64; 2]> {
    let r = V4Pool::at(pool_of(case), &bench.chain())
        .ok()?
        .tracked_reserves(&bench.chain())
        .ok()?;
    Some([r.coin, r.pc])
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
/// as the module quoted it**: what left the trader, what reached it, no
/// fees, the reserves the program left, the trader's trade.
#[test]
fn a_swap_reads_back_as_the_module_quoted_it() {
    let mut read_back = 0;
    for (name, case, fresh) in recorded(CASES) {
        let [coin, pc] = mints(&fresh, &case);
        let Some(before) = reserves(&fresh, &case) else {
            continue;
        };
        for (input, output) in [(coin, pc), (pc, coin)] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let mut bench = fresh.clone();
                let Some(pool) = open(&bench, &case) else {
                    continue;
                };
                let of = |mint: Address| before[usize::from(mint == pc)];
                let pinned = match mode {
                    Mode::ExactIn => of(input) / PART,
                    _ => of(output) / PART,
                }
                .max(1);
                let what = format!("{name}: {input} for {output}, {pinned} pinned ({mode:?})");
                let Ok(q) = quote(&bench, &*pool, &input, pinned, mode, Walk::WIDEST) else {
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
                let buf = decode::run(&mut bench, &leg).unwrap_or_else(|why| panic!("{why}"));
                let trader = bench.trader;
                assert_eq!(moved(&buf, &trader, &input), -i128::from(paid), "{what}");
                assert_eq!(moved(&buf, &trader, &output), i128::from(got), "{what}");
                let after = reserves(&bench, &case).expect("the pool after the swap");
                let after = [
                    after[usize::from(input == pc)],
                    after[usize::from(output == pc)],
                ];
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
                        (program::PROGRAM, trader, Some(pool.key()), Some(coin)),
                        "{what}"
                    );
                    for (side, mint, atoms) in [(&l.input, input, paid), (&l.output, output, got)] {
                        let stored = bench.account(&mint).expect("the mint");
                        let decimals = dad_token::mint::decimals(&stored.data).expect("a mint");
                        assert_eq!(
                            (side.mint, side.atoms, side.decimals),
                            (mint, atoms, Some(decimals)),
                            "{what}"
                        );
                        assert!(side.account.is_some(), "{what}: the trader's account");
                    }
                    assert!(l.fees.is_empty(), "{what}: the program states no fee");
                    assert_eq!(
                        l.reserves_after,
                        Some(after),
                        "{what}: the pool the program left"
                    );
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
    assert_eq!(read_back, 24, "swaps read back");
}
