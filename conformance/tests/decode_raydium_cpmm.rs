//! **What the Raydium CPMM decoder reads of a swap its program ran is what
//! the module quoted, to the atom.**
//!
//! On every recorded pool (quoted in SOL and in USDC, of each rate, that
//! takes its creator's fee on either side or on both, owes fees out of its
//! vaults, holds mints of Token-2022 that withhold a fee on a transfer or
//! guard their accounts), the module quotes and builds a swap each way,
//! with its input pinned and with its output pinned, and the program runs
//! each with no slippage. The transaction is read back as the chain ran it
//! ([`decode::run`]) and the decoder reads it alone. Each is held to:
//!
//! - one leg, of the program's own call, by the trader, on the pool, which
//!   names no mint its pool prices over the other: its input what left the
//!   trader's account of that mint and its output what reached its account
//!   of the other, as the token balances say, each what the quote said,
//!   each with the trader's account and the decimals of its mint;
//! - its fees in the input's mint, together, the fee the quote states (the
//!   trade fee, and the creator's where the pool takes it there); its fee
//!   in the output's mint the creator's the pool takes there, as the pool
//!   prices the swap;
//! - no reserves after it: the transaction holds no later swap on the pool;
//! - one trade of the trader, of the two amounts.
//!
//! And two swaps on one pool in one transaction, a swap and a swap back of
//! half of what it got: the first says as its reserves after it the pool's
//! two vaults less every fee they owe once it ran, as the module reads the
//! pool's account the program left (the protocol's and the fund's shares of
//! the trade fee owed with the rest); the second says none.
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
use dad_tx::budget::COMPUTE_UNITS_MOST;
use dad_tx::ix;
use dad_venue::{Candidate, LegReq, Mode, Pool, Query, Role, Venue, Walk};
use dad_venue_raydium_cpmm::accounts::PoolState;
use dad_venue_raydium_cpmm::decode::DECODER;
use dad_venue_raydium_cpmm::{program, CpmmPool, MODULE};

const CASES: &str = "raydium-cpmm-";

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

fn open(bench: &Bench, case: &Case) -> Arc<dyn Pool> {
    let key = pool_of(case);
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

/// The pool's two mints, token 0's first, as its account names them.
fn mints(bench: &Bench, case: &Case) -> [Address; 2] {
    let state = PoolState::decode(&bench.account(&pool_of(case)).expect("the pool").data)
        .expect("a pool's account");
    [state.token_0_mint, state.token_1_mint]
}

/// What the pool prices on of `mint`, its vault less what it owes.
fn reserve(bench: &Bench, case: &Case, mint: &Address) -> u64 {
    let r = CpmmPool::at(pool_of(case), &bench.chain())
        .expect("the pool")
        .tracked_reserves(&bench.chain())
        .expect("its reserves");
    if *mint == mints(bench, case)[0] {
        r.token_0
    } else {
        r.token_1
    }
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
/// fees on each side, no reserves after it, the trader's trade.
#[test]
fn a_swap_reads_back_as_the_module_quoted_it() {
    let mut read_back = 0;
    for (name, case, fresh) in recorded(CASES) {
        let [token_0, token_1] = mints(&fresh, &case);
        for (input, output) in [(token_0, token_1), (token_1, token_0)] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let mut bench = fresh.clone();
                let pool = open(&bench, &case);
                let pinned = match mode {
                    Mode::ExactIn => reserve(&bench, &case, &input) / PART,
                    _ => reserve(&bench, &case, &output) / PART,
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
                let typed = CpmmPool::at(pool_of(&case), &bench.chain()).expect("the pool");
                let priced = typed
                    .swap(&Query {
                        accounts: &bench.chain(),
                        clock: &bench.clock(),
                        input,
                        amount: pinned,
                        mode,
                        walk: Walk::WIDEST,
                    })
                    .expect("the pool prices what it quoted");
                let Some(leg) = leg(&mut bench, &*pool, &req) else {
                    continue;
                };
                let buf = decode::run(&mut bench, &leg).unwrap_or_else(|why| panic!("{why}"));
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
                    let fee_in: u64 = l
                        .fees
                        .iter()
                        .filter(|f| f.mint == input)
                        .map(|f| f.atoms)
                        .sum();
                    let fee_out: u64 = l
                        .fees
                        .iter()
                        .filter(|f| f.mint == output)
                        .map(|f| f.atoms)
                        .sum();
                    assert_eq!(fee_in, q.fee_amount, "{what}: the fee the quote states");
                    assert_eq!(
                        fee_out,
                        priced.output_fee(),
                        "{what}: the creator's fee on the output"
                    );
                    assert_eq!(l.reserves_after, None, "{what}: no later swap");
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
    assert_eq!(read_back, 95, "swaps read back");
}

/// **Two swaps on one pool in one transaction read back the reserves
/// between them**: a swap of token 0 for token 1, its input pinned, and a
/// swap back of half of what it got. The first says as its reserves after
/// it what the module reads of the pool the program left after it alone
/// (its two vaults less every fee they owe, the protocol's and the fund's
/// shares of its trade fee among them), of its input's mint and of its
/// output's; the second, the last on the pool, says none.
#[test]
fn two_swaps_on_one_pool_read_back_the_reserves_between_them() {
    let mut read_back = 0;
    for (name, case, fresh) in recorded(CASES) {
        let [token_0, token_1] = mints(&fresh, &case);
        let mut bench = fresh.clone();
        let pool = open(&bench, &case);
        let amount = (reserve(&bench, &case, &token_0) / PART).max(1);
        let what = format!("{name}: {amount} of token 0 and half back");
        let Ok(q) = quote(
            &bench,
            &*pool,
            &token_0,
            amount,
            Mode::ExactIn,
            Walk::WIDEST,
        ) else {
            continue;
        };
        let req = request(&bench, &*pool, &token_0, amount, q.amount, Mode::ExactIn);
        let Some(first) = leg(&mut bench, &*pool, &req) else {
            continue;
        };
        // The first alone: the pool the program leaves after it.
        let mut alone = bench.clone();
        decode::run(&mut alone, &first).unwrap_or_else(|why| panic!("{why}"));
        let after = [
            reserve(&alone, &case, &token_0),
            reserve(&alone, &case, &token_1),
        ];
        let back = q.amount / 2;
        let pool_after = open(&alone, &case);
        let Ok(q_back) = quote(
            &alone,
            &*pool_after,
            &token_1,
            back,
            Mode::ExactIn,
            Walk::WIDEST,
        ) else {
            continue;
        };
        let req_back = request(
            &alone,
            &*pool_after,
            &token_1,
            back,
            q_back.amount,
            Mode::ExactIn,
        );
        let Ok(second) = pool_after.leg(&req_back, &alone.chain(), &alone.clock()) else {
            continue;
        };
        // Both in one transaction, on the bench before the first.
        let mut instructions = vec![ix::compute_unit_limit(COMPUTE_UNITS_MOST)];
        for account in first.token_accounts.iter().chain(&second.token_accounts) {
            let (create, _) = ix::create_associated_account(
                &bench.payer,
                &account.owner,
                &account.mint,
                &account.token_program,
                &bench.chain(),
            )
            .expect("a token account of the leg has an address");
            instructions.push(create);
        }
        instructions.extend(first.before.iter().cloned());
        instructions.push(first.swap.clone());
        instructions.extend(second.before.iter().cloned());
        instructions.push(second.swap.clone());
        let buf = decode::send(&mut bench, &instructions).unwrap_or_else(|why| panic!("{why}"));
        read(&buf, token_1, |d| {
            let [a, b] = d.legs() else {
                panic!("{what}: two legs, read {:?}", d.legs());
            };
            assert_eq!(
                (a.input.mint, a.output.mint, b.input.mint),
                (token_0, token_1, token_1),
                "{what}"
            );
            assert_eq!(
                a.reserves_after,
                Some(after),
                "{what}: the reserves between"
            );
            assert_eq!(b.reserves_after, None, "{what}: the last swap on the pool");
        });
        read_back += 1;
    }
    assert_eq!(read_back, 22, "pairs of swaps read back");
}
