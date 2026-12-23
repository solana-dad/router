//! **Routes on pools recorded together, at one slot.**
//!
//! A route case (`cases/routes/<name>`) is the chain at one slot as far as
//! the swaps of several pools read it: the first pool recorded with every
//! address the others' swaps read and name, in one answer of the node.
//! On it, routes are what a search serves: priced on the bench, built by
//! `dad_assembler::build` for the bench's trader with no slippage, and run
//! as built ([`route::land`]). Each lands and pays its quote to the atom,
//! and asked one atom more than its last step pays it is refused. No end
//! here is the payer's lamports: each `swap` instruction holds them to
//! the rent its venues' calls take inside it and no more, which is what
//! they did across it alone ([`route::payer_across_swap`]). Every
//! address a built transaction names is one the case accounts for: on
//! the bench, or asked for at the slot and found absent, but for the
//! `swap` program's config, which the test makes ([`route::deploy`]).
//! Each is built as the service sends it too, version 1 with its bytes
//! written, and fits; the three steps would not fit version 0.
//!
//! - `coin-sol-usdc-coin`: a Meteora DAMM v2 pool of a coin and SOL,
//!   Orca Whirlpool's and Raydium CPMM's of SOL and USDC, and a DAMM v2
//!   pool of another coin and USDC. SOL to USDC split over the two pools
//!   of SOL and USDC; the coin to SOL to USDC; the same on to the other
//!   coin, three steps; the other coin back to the first by the other
//!   road.
//! - `curve-sol-usdc`: a Moonit curve, whose SOL is native, Raydium
//!   CPMM's and Raydium V4's pools of SOL and USDC. SOL to USDC split
//!   over the two pools; USDC to SOL to the curve's coin, its SOL
//!   unwrapped between the two legs; the coin to SOL to USDC.
//! - `usdc-usd-infra-dollars`: Orca Whirlpool's pool of USDC and
//!   USD.infra, and M Swap's five dollars. Each of M Swap's ten pairs
//!   alone, both ways; USDC to USD.infra to each other dollar, and each
//!   back to USDC.

use std::sync::Arc;

use dad_assembler::{Built, Declined, Form};
use dad_conformance::proof::{is_an_error_of, unaccounted};
use dad_conformance::route::{
    allowance_of, chain, floor_of, land, payer_across_swap, Ask, Market, RouteOf,
};
use dad_search::route::Step;
use dad_token::address::{INSTRUCTIONS_SYSVAR, WRAPPED_SOL_MINT};
use dad_tx::wire::Version;
use dad_venue::{Address, Pool, Venue};
use dad_wire::SwapError;

const USDC: Address = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");

/// The trader's account of `mint` under `pool`'s side of it.
fn account_of(market: &Market, pool: &dyn Pool, mint: &Address) -> Address {
    let side = pool.pair().side(mint).expect("a side of the pool");
    dad_token::pda::ata(&market.bench.trader, &side.token_program, mint).unwrap()
}

/// **Every address `built` names is one the route case accounts for**,
/// but the config the test made.
fn accounted(market: &Market, built: &Built, deploy: &dad_assembler::Deploy, what: &str) {
    let named = built
        .instructions
        .iter()
        .flat_map(|ix| {
            ix.accounts
                .iter()
                .map(|meta| meta.pubkey)
                .chain([ix.program_id])
        })
        .filter(|key| *key != deploy.config && *key != INSTRUCTIONS_SYSVAR);
    let (_, case) = &market.cases[0];
    let missing = unaccounted(case, &market.bench, named);
    assert!(missing.is_empty(), "{what}: not in the case: {missing:?}");
}

/// **Builds `routes`, lands them, holds them to their quotes**, and asks
/// the last route one atom more than its last step pays.
fn holds(market: &Market, deploy: &dad_assembler::Deploy, routes: &[RouteOf<'_>], what: &str) {
    let built = market
        .build(deploy, routes, &Ask::EXACT_IN, &market.bench.chain())
        .unwrap_or_else(|why| panic!("{what}: declined: {why}"));
    assert_eq!(built.form, Form::Route, "{what}");
    assert_eq!(built.swaps.len(), routes.len(), "{what}");
    accounted(market, &built, deploy, what);
    let ran =
        land(market, &built, &built.instructions).unwrap_or_else(|why| panic!("{what}: {why}"));
    let lasts: Vec<(&dyn Pool, Step)> = routes
        .iter()
        .map(|(steps, _)| *steps.last().unwrap())
        .collect();
    let (pool, last) = lasts[0];
    let paid: u64 = lasts.iter().map(|(_, step)| step.amount_out).sum();
    let trader = market.bench.trader;
    if last.output == WRAPPED_SOL_MINT {
        assert!(built.rent.exact, "{what}");
        assert_eq!(
            ran.outcome.lamport_delta(&trader),
            i128::from(paid) - i128::from(ran.outcome.fee) - i128::from(built.rent.retained()),
            "{what}: the SOL it paid"
        );
    } else {
        assert_eq!(
            ran.outcome
                .token_delta(&account_of(market, pool, &last.output)),
            i128::from(paid),
            "{what}: what it paid"
        );
    }
    // Each route's floor is its last step's quote: no end here is the
    // payer's own lamports. Its box is the rent the venues' calls take
    // inside the swap, which is what its lamports did there.
    for (nth, (_, step)) in lasts.iter().enumerate() {
        assert_eq!(
            floor_of(&built, nth),
            Some(step.amount_out),
            "{what}: the floor"
        );
        let across =
            payer_across_swap(market, &built, nth).unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            allowance_of(&built, nth).map(i128::from),
            Some(-across),
            "{what}: the payer's box"
        );
    }
    // The last route asked one atom more.
    let nth = routes.len() - 1;
    let floor = floor_of(&built, nth).unwrap();
    let mut greedy: Vec<Vec<(&dyn Pool, Step)>> =
        routes.iter().map(|(steps, _)| steps.to_vec()).collect();
    let (venue_pool, step) = greedy[nth].last_mut().unwrap();
    step.amount_out += 1;
    let program = venue_pool.info().program;
    let asked: Vec<RouteOf<'_>> = greedy
        .iter()
        .zip(routes)
        .map(|(steps, (_, share))| (steps.as_slice(), *share))
        .collect();
    let over = market
        .build(deploy, &asked, &Ask::EXACT_IN, &market.bench.chain())
        .unwrap_or_else(|why| panic!("{what}: one atom over: {why}"));
    assert_eq!(floor_of(&over, nth), Some(floor + 1), "{what}");
    let why = market
        .bench
        .clone()
        .send(&over.instructions)
        .err()
        .unwrap_or_else(|| panic!("{what}: one atom over lands"));
    let at = usize::from(over.swaps[nth]);
    let at_the_floor = why.starts_with(&format!(
        "InstructionError({at}, Custom({}))",
        SwapError::ClaimBelowFloor.code()
    ));
    // A leg whose amount is its output's spends more to pay it.
    let over_its_input = why.starts_with(&format!(
        "InstructionError({at}, Custom({}))",
        SwapError::ClaimAboveCap.code()
    ));
    let the_venues =
        why.starts_with(&format!("InstructionError({at}, ")) && is_an_error_of(&why, &program);
    assert!(
        at_the_floor || over_its_input || the_venues,
        "{what}: one atom over: {why}"
    );
    // As the service sends it: version 1, its bytes written.
    let blockhash = market.bench.svm.latest_blockhash().to_bytes();
    let sent = market
        .build_as(
            deploy,
            routes,
            &Ask::EXACT_IN,
            &market.bench.chain(),
            Version::V1,
            Some(blockhash),
        )
        .unwrap_or_else(|why| panic!("{what}: as the service sends it: {why}"));
    let bytes = sent.transaction.map_or(0, |transaction| transaction.len());
    println!(
        "{what}: lands at its quote, {paid}; burnt {} of {}; loads {} as the chain counts, \
         declared {}; {bytes} bytes as the service sends it",
        ran.outcome.compute_units, built.compute_units, ran.loaded.chain, ran.loaded.declared
    );
}

/// A route of `pools`, priced as an exact-in chain from `amount` of
/// `input`.
fn priced<'a>(
    market: &Market,
    pools: &[&'a dyn Pool],
    input: Address,
    amount: u64,
) -> Vec<(&'a dyn Pool, Step)> {
    let steps = chain(&market.bench, pools, input, amount);
    pools.iter().copied().zip(steps).collect()
}

#[test]
fn routes_on_pools_recorded_at_one_slot_pay_their_quotes() {
    let mut landed = 0;
    let sol = 1_000_000_000;

    // A coin, SOL, USDC and another coin.
    let mut market = Market::recorded("coin-sol-usdc-coin");
    let venues: [&dyn Venue; 3] = [
        &dad_venue_meteora_damm_v2::MODULE,
        &dad_venue_orca_whirlpool::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
    ];
    let deploy = market.deploy(&venues);
    let damm: Vec<Arc<dyn Pool>> = market.pools(&dad_venue_meteora_damm_v2::MODULE);
    assert_eq!(damm.len(), 2);
    let whirlpool = market.pool(&dad_venue_orca_whirlpool::MODULE);
    let cpmm = market.pool(&dad_venue_raydium_cpmm::MODULE);
    let (whirlpool, cpmm): (&dyn Pool, &dyn Pool) = (&*whirlpool, &*cpmm);
    let usdc = whirlpool.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let of_sol = |pool: &&Arc<dyn Pool>| pool.pair().has(&WRAPPED_SOL_MINT);
    let first: &dyn Pool = &**damm.iter().find(of_sol).unwrap();
    let last: &dyn Pool = &**damm.iter().find(|pool| !of_sol(pool)).unwrap();
    let coin = first.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let other = last.pair().other(&usdc.mint).unwrap();

    let a = priced(&market, &[whirlpool], WRAPPED_SOL_MINT, sol * 3 / 5);
    let b = priced(&market, &[cpmm], WRAPPED_SOL_MINT, sol * 2 / 5);
    holds(
        &market,
        &deploy,
        &[(&a, 6_000), (&b, 4_000)],
        "SOL to USDC, split",
    );
    landed += 1;
    let trader = market.bench.trader;
    let held = chain(&market.bench, &[first], WRAPPED_SOL_MINT, sol / 10)[0].amount_out;
    market
        .bench
        .fund(&trader, &coin.mint, &coin.token_program, held)
        .unwrap();
    let two = priced(&market, &[first, whirlpool], coin.mint, held);
    holds(&market, &deploy, &[(&two, 10_000)], "a coin to SOL to USDC");
    landed += 1;
    let three = priced(&market, &[first, whirlpool, last], coin.mint, held);
    holds(
        &market,
        &deploy,
        &[(&three, 10_000)],
        "a coin to SOL to USDC to another coin",
    );
    landed += 1;
    // The same three steps do not fit version 0 once its bytes are
    // written: the size is held where the bytes are, and a route the
    // service could not send is declined, not served.
    let blockhash = market.bench.svm.latest_blockhash().to_bytes();
    assert_eq!(
        market
            .build_as(
                &deploy,
                &[(&three, 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
                Version::V0,
                Some(blockhash),
            )
            .map(|built| built.form),
        Err(Declined::WireLimit),
        "three steps, past version 0's bytes"
    );
    let other_held = three[2].1.amount_out;
    market
        .bench
        .fund(&trader, &other.mint, &other.token_program, other_held)
        .unwrap();
    let back = priced(&market, &[last, cpmm, first], other.mint, other_held);
    holds(
        &market,
        &deploy,
        &[(&back, 10_000)],
        "the other coin to USDC to SOL to the coin",
    );
    landed += 1;

    // A curve of native SOL, SOL and USDC.
    let mut market = Market::recorded("curve-sol-usdc");
    let venues: [&dyn Venue; 3] = [
        &dad_venue_moonit::MODULE,
        &dad_venue_raydium_cpmm::MODULE,
        &dad_venue_raydium_v4::MODULE,
    ];
    let deploy = market.deploy(&venues);
    let pools: Vec<Arc<dyn Pool>> = venues.iter().map(|venue| market.pool(*venue)).collect();
    let [curve, cpmm, v4]: [&dyn Pool; 3] = [&*pools[0], &*pools[1], &*pools[2]];
    assert!(curve.pair().side(&WRAPPED_SOL_MINT).unwrap().native);
    let coin = curve.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let usdc = cpmm.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let a = priced(&market, &[cpmm], WRAPPED_SOL_MINT, sol * 3 / 5);
    let b = priced(&market, &[v4], WRAPPED_SOL_MINT, sol * 2 / 5);
    holds(
        &market,
        &deploy,
        &[(&a, 6_000), (&b, 4_000)],
        "SOL to USDC, split, by CPMM and V4",
    );
    landed += 1;
    let trader = market.bench.trader;
    let usdc_held = b[0].1.amount_out;
    market
        .bench
        .fund(&trader, &usdc.mint, &usdc.token_program, usdc_held)
        .unwrap();
    let buy = priced(&market, &[v4, curve], usdc.mint, usdc_held);
    holds(
        &market,
        &deploy,
        &[(&buy, 10_000)],
        "USDC to SOL to the curve's coin",
    );
    landed += 1;
    let coin_held = buy[1].1.amount_out;
    market
        .bench
        .fund(&trader, &coin.mint, &coin.token_program, coin_held)
        .unwrap();
    let sell = priced(&market, &[curve, cpmm], coin.mint, coin_held / 2);
    holds(
        &market,
        &deploy,
        &[(&sell, 10_000)],
        "the curve's coin to SOL to USDC",
    );
    landed += 1;

    // USDC, and the dollars M Swap turns into one another.
    let mut market = Market::recorded("usdc-usd-infra-dollars");
    let venues: [&dyn Venue; 2] = [&dad_venue_orca_whirlpool::MODULE, &dad_venue_m_swap::MODULE];
    let deploy = market.deploy(&venues);
    let whirlpool = market.pool(&dad_venue_orca_whirlpool::MODULE);
    let whirlpool: &dyn Pool = &*whirlpool;
    let dollars = market.pools(&dad_venue_m_swap::MODULE);
    assert_eq!(dollars.len(), 10);
    let usdc = whirlpool.pair().side(&USDC).unwrap();
    let infra = whirlpool.pair().other(&USDC).unwrap();
    let between = |a: &Address, b: &Address| -> &dyn Pool {
        let of = |pool: &&Arc<dyn Pool>| pool.pair().has(a) && pool.pair().has(b);
        &**dollars.iter().find(of).unwrap()
    };
    let trader = market.bench.trader;
    let held = 100_000_000;
    let mut sides = vec![usdc];
    for pool in &dollars {
        for side in [pool.pair().base, pool.pair().quote] {
            if sides.iter().all(|known| known.mint != side.mint) {
                sides.push(side);
            }
        }
    }
    assert_eq!(sides.len(), 6);
    for side in &sides {
        market
            .bench
            .fund(&trader, &side.mint, &side.token_program, 2 * held)
            .unwrap();
    }
    for pool in &dollars {
        for side in [pool.pair().base, pool.pair().quote] {
            let one = priced(&market, &[&**pool], side.mint, held);
            let what = format!("{} to {}", one[0].1.input, one[0].1.output);
            holds(&market, &deploy, &[(&one, 10_000)], &what);
            landed += 1;
        }
    }
    let others = sides
        .iter()
        .filter(|side| side.mint != usdc.mint && side.mint != infra.mint);
    for side in others {
        let swap = between(&infra.mint, &side.mint);
        let there = priced(&market, &[whirlpool, swap], usdc.mint, held);
        let what = format!("USDC to USD.infra to {}", side.mint);
        holds(&market, &deploy, &[(&there, 10_000)], &what);
        let back = priced(&market, &[swap, whirlpool], side.mint, held);
        let what = format!("{} to USD.infra to USDC", side.mint);
        holds(&market, &deploy, &[(&back, 10_000)], &what);
        landed += 2;
    }

    println!("routes landed on route cases: {landed}");
    assert_eq!(landed, 35);
}
