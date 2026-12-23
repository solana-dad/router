//! **Routes through a leg that leaves a remainder of its input**, on the
//! programs' own executables.
//!
//! The SPL token-swap family and Aldrin take of an input only what their
//! curve needs: a few atoms may stay in the account the leg pays from
//! (`Kept::Dust`). In the middle of a route:
//!
//! - wrapped SOL the route made: the transaction lands, pays its quote to
//!   the atom, and closes the account over the dust, which goes back to
//!   the wallet with the rent;
//! - another mint, with no account for it: declined, since the account
//!   could not close and would cost its rent;
//! - another mint the wallet has an account of: lands, and the dust stays
//!   in that account.
//!
//! At the start of a route the dust stays with the trader, inside the
//! claim on its source.

use dad_assembler::Declined;
use dad_conformance::bench::Outcome;
use dad_conformance::route::{chain, source_box_of, with_loaded_limit, Ask, Market};
use dad_conformance::Bench;
use dad_token::address::WRAPPED_SOL_MINT;
use dad_token::pda;
use dad_venue::{Address, Kept, Mode, Pool, Query, Venue, Walk};

/// The pools that sell SOL for a dollar, where dust stays.
const DOLLARS: [(&str, &dyn Venue); 7] = [
    ("aldrin-sol-usdc", &dad_venue_aldrin::MODULE),
    ("token-swap-sol-usdt", &dad_venue_token_swap::MODULE),
    ("orca-v2-sol-usdc", &dad_venue_orca_v2::MODULE),
    ("saros-sol-usdc", &dad_venue_saros::MODULE),
    ("stepn-sol-usdc", &dad_venue_stepn::MODULE),
    ("penguin-sol-usdc", &dad_venue_penguin::MODULE),
    ("dexlab-sol-usdc", &dad_venue_dexlab::MODULE),
];

/// The token account the bench's trader has, or would have, of `mint`.
fn account_of(market: &Market, pool: &dyn Pool, mint: &Address) -> Address {
    let pair = pool.pair();
    let side = if pair.base.mint == *mint {
        pair.base
    } else {
        pair.quote
    };
    pda::ata(&market.bench.trader, &side.token_program, mint).unwrap()
}

fn keeps(market: &Market, pool: &dyn Pool, input: Address, amount: u64) -> Kept {
    let clock = market.bench.clock();
    pool.keeps_input(&Query {
        accounts: &market.bench.chain(),
        clock: &clock,
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })
}

/// The one pool of `venue` that trades `mint`.
fn pool_of(market: &Market, venue: &dyn Venue, mint: &Address) -> std::sync::Arc<dyn Pool> {
    let mut found = market.pools(venue);
    found.retain(|pool| pool.pair().other(mint).is_some());
    assert_eq!(found.len(), 1, "{}: pools of {mint}", venue.info().name);
    found.remove(0)
}

/// Gives the trader `amount` of `mint`, one of `pool`'s.
fn fund(market: &mut Market, pool: &dyn Pool, mint: &Address, amount: u64) -> Address {
    let account = account_of(market, pool, mint);
    let program = market.bench.account(mint).unwrap().owner;
    let trader = market.bench.trader;
    let funded = market.bench.fund(&trader, mint, &program, amount).unwrap();
    assert_eq!(funded, account);
    account
}

/// What `pool` was paid of what it sells for: the one of its vaults that
/// rose.
fn paid_in(market: &Market, pool: &dyn Pool, input: &Address, ran: &Outcome) -> u64 {
    let reads = pool.reads(input, Walk::WIDEST, &market.bench.chain());
    let vault = reads
        .iter()
        .find(|key| ran.tokens.contains_key(key) && ran.token_delta(key) > 0)
        .expect("a vault that rose");
    u64::try_from(ran.token_delta(vault)).unwrap()
}

#[test]
fn a_route_through_wrapped_sol_closes_it_over_the_dust() {
    let (mut landed, mut with_dust) = (0, 0);
    for (case, venue) in DOLLARS {
        let mut market = Market::of(&["orca-v2-orca-sol", case]);
        let first: &dyn Venue = &dad_venue_orca_v2::MODULE;
        let mut venues = vec![first];
        if case != "orca-v2-sol-usdc" {
            venues.push(venue);
        }
        let deploy = market.deploy(&venues);
        let coin = coin_of(&market);
        let into = pool_of(&market, first, &coin);
        let dollars = market
            .pools(venue)
            .into_iter()
            .find(|pool| pool.key() != into.key())
            .unwrap();
        fund(&mut market, &*into, &coin, 1_000_000_000_000);
        let middle = account_of(&market, &*into, &WRAPPED_SOL_MINT);
        for amount in [1_000_000, 1_234_567, 7_654_321, 20_000_003, 33_333_333] {
            let what = format!("{case}: {amount}");
            let pools: [&dyn Pool; 2] = [&*into, &*dollars];
            let steps = chain(&market.bench, &pools, coin, amount);
            let sol = steps[1].amount_in;
            assert_eq!(
                keeps(&market, &*dollars, WRAPPED_SOL_MINT, sol),
                Kept::Dust,
                "{what}"
            );
            let route = [(pools[0], steps[0]), (pools[1], steps[1])];
            let built = market
                .build(
                    &deploy,
                    &[(&route, 10_000)],
                    &Ask::EXACT_IN,
                    &market.bench.chain(),
                )
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let mut bench = market.bench.clone();
            let ran = bench
                .send(&with_loaded_limit(&built.instructions, built.loaded_bytes))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let received = account_of(&market, &*dollars, &steps[1].output);
            assert_eq!(
                ran.token_delta(&received),
                i128::from(steps[1].amount_out),
                "{what}: pays its quote"
            );
            assert!(bench.holds_no_account(&middle), "{what}: closed");
            let dust = sol - paid_in(&market, &*dollars, &WRAPPED_SOL_MINT, &ran);
            assert_eq!(
                ran.lamport_delta(&market.bench.payer),
                i128::from(dust) - i128::from(ran.fee) - i128::from(rent_of(&bench, &received)),
                "{what}: the dust and the middle's rent come back"
            );
            landed += 1;
            with_dust += u32::from(dust > 0);
        }
    }
    assert_eq!((landed, with_dust), (35, 34), "landed, left dust");
}

/// The coin the pool of `orca-v2-orca-sol` trades for SOL.
fn coin_of(market: &Market) -> Address {
    let pools = market.pools(&dad_venue_orca_v2::MODULE);
    let (_, case) = &market.cases[0];
    let pool = pools
        .iter()
        .find(|pool| case.accounts.contains_key(&pool.key()))
        .unwrap();
    pool.pair().other(&WRAPPED_SOL_MINT).unwrap().mint
}

/// The lamports of a token account the route made.
fn rent_of(bench: &Bench, account: &Address) -> u64 {
    bench.account(account).unwrap().lamports
}

/// SOL into mSOL on Orca's stable curve, which takes its input whole, and
/// mSOL into USDT on Aldrin.
#[test]
fn a_route_leaves_dust_only_in_an_account_the_wallet_has() {
    let mut market = Market::of(&["orca-v2-stable-msol-sol", "aldrin-msol-usdt"]);
    let (orca, aldrin): (&dyn Venue, &dyn Venue) =
        (&dad_venue_orca_v2::MODULE, &dad_venue_aldrin::MODULE);
    let deploy = market.deploy(&[orca, aldrin]);
    let (stake, dollars) = (market.pool(orca), market.pool(aldrin));
    let msol = stake.pair().other(&WRAPPED_SOL_MINT).unwrap().mint;
    let (mut declined, mut landed, mut with_dust) = (0, 0, 0);
    for held in [None, Some(0), Some(77)] {
        if let Some(amount) = held {
            fund(&mut market, &*stake, &msol, amount);
        }
        let middle = account_of(&market, &*stake, &msol);
        for amount in [1_000_000, 12_345_678, 100_000_001, 333_333_333] {
            let what = format!("{amount} lamports, {held:?} mSOL");
            let pools: [&dyn Pool; 2] = [&*stake, &*dollars];
            let steps = chain(&market.bench, &pools, WRAPPED_SOL_MINT, amount);
            let bought = steps[1].amount_in;
            assert_eq!(
                keeps(&market, &*dollars, msol, bought),
                Kept::Dust,
                "{what}"
            );
            let route = [(pools[0], steps[0]), (pools[1], steps[1])];
            let built = market.build(
                &deploy,
                &[(&route, 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
            );
            if held.is_none() {
                assert!(
                    matches!(&built, Err(Declined::Unbuildable(why)) if why.contains("dust")),
                    "{what}: {:?}",
                    built.err()
                );
                declined += 1;
                continue;
            }
            let built = built.unwrap_or_else(|why| panic!("{what}: {why}"));
            let mut bench = market.bench.clone();
            let ran = bench
                .send(&with_loaded_limit(&built.instructions, built.loaded_bytes))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let received = account_of(&market, &*dollars, &steps[1].output);
            assert_eq!(
                ran.token_delta(&received),
                i128::from(steps[1].amount_out),
                "{what}: pays its quote"
            );
            let dust = bought - paid_in(&market, &*dollars, &msol, &ran);
            assert_eq!(
                ran.token_delta(&middle),
                i128::from(dust),
                "{what}: the dust stays in the wallet's account"
            );
            landed += 1;
            with_dust += u32::from(dust > 0);
        }
    }
    assert_eq!(
        (declined, landed, with_dust),
        (4, 8, 6),
        "declined, landed, left dust"
    );
}

/// SOL into USDC on Aldrin, and USDC into GMT: the first leg leaves the
/// dust in the wrapped account the route was fed from.
#[test]
fn a_route_that_starts_with_the_leg_gives_the_dust_back() {
    let mut market = Market::of(&["aldrin-sol-usdc", "stepn-gmt-usdc"]);
    let (aldrin, stepn): (&dyn Venue, &dyn Venue) =
        (&dad_venue_aldrin::MODULE, &dad_venue_stepn::MODULE);
    let deploy = market.deploy(&[aldrin, stepn]);
    let (dollars, coin) = (market.pool(aldrin), market.pool(stepn));
    let usdc = dollars.pair().other(&WRAPPED_SOL_MINT).unwrap().mint;
    let source = account_of(&market, &*dollars, &WRAPPED_SOL_MINT);
    let middle = account_of(&market, &*dollars, &usdc);
    let (mut landed, mut with_dust) = (0, 0);
    for amount in [1_000_000, 12_345_678, 50_000_001, 100_000_003] {
        let what = format!("{amount} lamports");
        let pools: [&dyn Pool; 2] = [&*dollars, &*coin];
        let steps = chain(&market.bench, &pools, WRAPPED_SOL_MINT, amount);
        // USDC into GMT leaves nothing: the pool holds more atoms of GMT.
        assert_eq!(
            keeps(&market, &*coin, usdc, steps[1].amount_in),
            Kept::Nothing,
            "{what}"
        );
        let route = [(pools[0], steps[0]), (pools[1], steps[1])];
        let built = market
            .build(
                &deploy,
                &[(&route, 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            source_box_of(&built, 0),
            Some((-(amount as i64), 0)),
            "{what}: the source may keep the dust"
        );
        let mut bench = market.bench.clone();
        let ran = bench
            .send(&with_loaded_limit(&built.instructions, built.loaded_bytes))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let received = account_of(&market, &*coin, &steps[1].output);
        assert_eq!(
            ran.token_delta(&received),
            i128::from(steps[1].amount_out),
            "{what}: pays its quote"
        );
        assert!(bench.holds_no_account(&source), "{what}: the source closed");
        assert!(bench.holds_no_account(&middle), "{what}: the middle closed");
        let took = paid_in(&market, &*dollars, &WRAPPED_SOL_MINT, &ran);
        assert_eq!(
            ran.lamport_delta(&market.bench.payer),
            -i128::from(took) - i128::from(ran.fee) - i128::from(rent_of(&bench, &received)),
            "{what}: the trader paid what the pool took"
        );
        landed += 1;
        with_dust += u32::from(took < amount);
    }
    assert_eq!((landed, with_dust), (4, 4), "landed, left dust");
}
