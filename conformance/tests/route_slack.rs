//! **The rent of an account a leg may create is never room in a native
//! floor.**
//!
//! Pump.fun and PumpSwap keep an account of each trader's volume. A leg
//! whose caller does not hold it (`Held::NotHeld`) used to declare its
//! rent as taken inside the swap, at the most a creation costs; where the
//! route ends in the payer's own lamports, the build lowered the floor by
//! that rent, and where the account was already there the venue took
//! nothing: the lowered floor was room for a trade ahead of the route,
//! which then paid under the least return the build stated and landed.
//!
//! Not held, the leg now runs the program's creation first, by the payer:
//! its rent is paid ahead, never in the swap, and where the account is
//! there the creation takes nothing. The route built not holding the
//! account has its floor at the least return, as one built holding it;
//! sent as it is, it lands and leaves the account as it was; after the
//! trade ahead, both are refused, by the venue at the minimum written into
//! its data or by the `swap` program at the floor. (A router that builds
//! for a wallet reads the account in the wallet's one read,
//! `Pool::trader_reads`, and builds no creation where it is there.)

use std::sync::Arc;

use dad_conformance::bench::Without;
use dad_conformance::proof::is_an_error_of;
use dad_conformance::route::{chain, floor_of, with_loaded_limit, Ask, Market};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::Pool;
use dad_wire::SwapError;

/// The swap program's word for a claim under its floor.
fn under_its_floor(why: &str, swap: usize, program: &dad_venue::Address) -> bool {
    why.starts_with(&format!(
        "InstructionError({swap}, Custom({}))",
        SwapError::ClaimBelowFloor.code()
    )) && why.contains(&format!("Program {program} failed"))
}

#[test]
fn an_account_there_but_not_held_leaves_a_native_floor_at_its_least_return() {
    let mut market = Market::of(&["pumpfun-sol-206"]);
    let venue = &dad_venue_pumpfun::MODULE;
    let deploy = market.deploy(&[venue]);
    let curve: Arc<dyn Pool> = market.pool(venue);
    let curve: &dyn Pool = &*curve;
    let trader = market.bench.trader;
    let accumulator = dad_venue_pumpfun::program::user_volume_accumulator(&trader).unwrap();
    let rent = market
        .bench
        .svm
        .minimum_balance_for_rent_exemption(dad_venue_pumpfun::ACCUMULATOR_LEN);
    assert_eq!(curve.trader_reads(&trader), [accumulator]);

    // A first buy, of three SOL: the trader's volume account is made, and
    // the trader holds the coin.
    let buy = chain(&market.bench, &[curve], WRAPPED_SOL_MINT, 3_000_000_000)[0];
    let built = market
        .build(
            &deploy,
            &[(&[(curve, buy)], 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap();
    market.bench.send(&built.instructions).unwrap();
    // The curve as the buy left it: a pool is quoted on its own state.
    let curve: Arc<dyn Pool> = market.pool(venue);
    let curve: &dyn Pool = &*curve;
    let there = market
        .bench
        .account(&accumulator)
        .expect("the account is made");
    assert_eq!(there.lamports, rent);
    let coin = curve.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let sold = buy.amount_out / 30;

    // The sale of a thirtieth, no slippage, built twice: by a caller that
    // does not hold the account, and by one that does.
    let sale = chain(&market.bench, &[curve], coin.mint, sold)[0];
    let route = [(curve, sale)];
    let unheld = Without(market.bench.chain(), accumulator);
    let loose = market
        .build(&deploy, &[(&route, 10_000)], &Ask::EXACT_IN, &unheld)
        .unwrap();
    let held = market
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap();
    assert_eq!(loose.min_return, sale.amount_out, "the least return stated");
    assert_eq!(held.min_return, sale.amount_out);
    assert_eq!(
        floor_of(&loose, 0),
        Some(sale.amount_out),
        "not held: the floor is the least return"
    );
    assert_eq!(floor_of(&held, 0), Some(sale.amount_out), "held: the floor");
    let creation =
        dad_venue_pumpfun::trade::init_user_volume_accumulator(&trader, &trader, &accumulator);
    assert!(
        loose.instructions.contains(&creation),
        "not held: created first"
    );
    assert!(!held.instructions.contains(&creation), "held: none");

    // Sent as the service's bytes are, its loaded bytes as declared: the
    // creation of an account that is there takes nothing.
    let landed = market
        .bench
        .clone()
        .send(&with_loaded_limit(&loose.instructions, loose.loaded_bytes))
        .unwrap_or_else(|why| panic!("not held: {why}"));
    assert_eq!(
        landed.lamports.get(&accumulator),
        Some(&(rent, rent)),
        "the account was there: no rent taken"
    );

    // A trade ahead: the smallest sale of the coin on the same curve after
    // which the route would pay under its least return by half the rent
    // or more, priced on the chain that sale leaves.
    let ahead_of = |market: &Market, ahead: u64| {
        let step = chain(&market.bench, &[curve], coin.mint, ahead)[0];
        market
            .build(
                &deploy,
                &[(&[(curve, step)], 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
            )
            .unwrap()
    };
    let before = market.bench.clone();
    let mut pays_after = |ahead: u64| {
        let built = ahead_of(&market, ahead);
        market.bench.send(&built.instructions).unwrap();
        let moved: Arc<dyn Pool> = market.pool(venue);
        let pays = chain(&market.bench, &[&*moved], coin.mint, sold)[0].amount_out;
        market.bench = before.clone();
        pays
    };
    let moved = |pays: u64| pays + rent / 2 <= sale.amount_out;
    let (mut lo, mut hi) = (1u64, buy.amount_out - sold);
    assert!(moved(pays_after(hi)), "room to move");
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if moved(pays_after(mid)) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    let pays = pays_after(lo);
    assert!(pays < sale.amount_out && pays > sale.amount_out - rent);
    let ahead = ahead_of(&market, lo);
    market.bench.send(&ahead.instructions).unwrap();

    // Not held and held alike: refused, by the venue or at the floor.
    for (what, built) in [("not held", &loose), ("held", &held)] {
        let why = market
            .bench
            .clone()
            .send(&with_loaded_limit(&built.instructions, built.loaded_bytes))
            .expect_err(what);
        assert!(
            under_its_floor(&why, usize::from(built.swaps[0]), &deploy.program)
                || is_an_error_of(&why, &curve.info().program),
            "{what}: {why}"
        );
    }
}
