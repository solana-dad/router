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
//! A buy on a launch curve, or on PumpSwap, leaves at most the atom its
//! fees round away, on some spends only: the same three hold, and in SOL it
//! is the wallet's.
//!
//! At the start of a route the dust stays with the trader, inside the
//! claim on its source.

use dad_assembler::Declined;
use dad_conformance::bench::Outcome;
use dad_conformance::proof::{request, swap};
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

/// The first amount from `from` on that, fed to the first of `pools`, has
/// the last of them leave dust (`kept`) of what it is fed.
fn fed(market: &Market, pools: &[&dyn Pool], input: Address, from: u64, kept: Kept) -> u64 {
    // Then wider apart: an atom of a mint in the middle is worth thousands
    // of the first's.
    let (near, far) = (from..from + 50_000, (from..).step_by(4_999));
    near.chain(far.take(50_000))
        .find(|amount| {
            let steps = chain(&market.bench, pools, input, *amount);
            let last = steps.last().unwrap();
            keeps(market, *pools.last().unwrap(), last.input, last.amount_in) == kept
        })
        .unwrap_or_else(|| panic!("nothing past {from} leaves {kept:?}"))
}

/// **A buy that leaves an atom, through the `swap` program**: SOL into the
/// coin of a launch curve, alone and behind USDC into SOL. The step names
/// the whole amount, the route pays its quote, and the lamport is the
/// wallet's.
#[test]
fn a_launch_curves_buy_in_a_route_leaves_the_wallet_its_atom() {
    let mut market = Market::of(&["pumpfun-sol-206", "raydium-cpmm-sol-usdc"]);
    let venues: [&dyn Venue; 2] = [&dad_venue_raydium_cpmm::MODULE, &dad_venue_pumpfun::MODULE];
    let deploy = market.deploy(&venues);
    let (cpmm, curve) = (market.pool(venues[0]), market.pool(venues[1]));
    let usdc = cpmm.pair().other(&WRAPPED_SOL_MINT).unwrap().mint;
    fund(&mut market, &*cpmm, &usdc, 1_000_000_000);
    let trader = market.bench.trader;
    let volume = dad_venue_pumpfun::program::user_volume_accumulator(&trader).unwrap();
    let whole: [&dyn Pool; 2] = [&*cpmm, &*curve];
    for (pools, input, from) in [
        (&whole[1..], WRAPPED_SOL_MINT, 50_001_301),
        (&whole[1..], WRAPPED_SOL_MINT, 1_234_567_890),
        (&whole[..], usdc, 5_000_001),
        (&whole[..], usdc, 123_456_789),
    ] {
        let amount = fed(&market, pools, input, from, Kept::Dust);
        let what = format!("{amount} of {input}");
        let steps = chain(&market.bench, pools, input, amount);
        let route: Vec<_> = pools.iter().copied().zip(steps.iter().copied()).collect();
        let built = market
            .build(
                &deploy,
                &[(&route, 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
            )
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(built.swaps.len(), 1, "{what}: one `swap`");
        let mut bench = market.bench.clone();
        let ran = bench
            .send(&with_loaded_limit(&built.instructions, built.loaded_bytes))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let last = steps.last().unwrap();
        let received = account_of(&market, &*curve, &last.output);
        assert_eq!(
            ran.token_delta(&received),
            i128::from(last.amount_out),
            "{what}: pays its quote"
        );
        // SOL the first step brought is not the wallet's to pay.
        let own = if pools.len() == 1 { last.amount_in } else { 0 };
        assert_eq!(
            ran.lamport_delta(&trader),
            1 - i128::from(own)
                - i128::from(ran.fee)
                - i128::from(rent_of(&bench, &received))
                - i128::from(rent_of(&bench, &volume)),
            "{what}: the wallet keeps the atom"
        );
    }
}

/// **The same of a pool quoted in USDC, behind SOL into USDC**: declined
/// where the route would have to make the wallet's USDC account and the
/// buy leaves an atom there, built where it leaves none, and with an
/// account of the wallet's own the atom stays in it.
fn a_buy_in_a_token_leaves_its_atom_in_the_wallets_account(case: &str, venue: &'static dyn Venue) {
    let mut market = Market::of(&["raydium-cpmm-sol-usdc", case]);
    let venues: [&dyn Venue; 2] = [&dad_venue_raydium_cpmm::MODULE, venue];
    let deploy = market.deploy(&venues);
    let (cpmm, curve) = (market.pool(venues[0]), market.pool(venues[1]));
    let usdc = cpmm.pair().other(&WRAPPED_SOL_MINT).unwrap().mint;
    let pools: [&dyn Pool; 2] = [&*cpmm, &*curve];
    let middle = account_of(&market, &*cpmm, &usdc);
    let with = fed(&market, &pools, WRAPPED_SOL_MINT, 50_000_001, Kept::Dust);
    let without = fed(&market, &pools, WRAPPED_SOL_MINT, 50_000_001, Kept::Nothing);
    let built = |market: &Market, amount: u64| {
        let steps = chain(&market.bench, &pools, WRAPPED_SOL_MINT, amount);
        let route = [(pools[0], steps[0]), (pools[1], steps[1])];
        let built = market.build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        );
        (built, steps[1])
    };
    let lands = |market: &Market, amount: u64, stays: i128| {
        let (built, last) = built(market, amount);
        let built = built.unwrap_or_else(|why| panic!("{amount}: {why}"));
        let mut bench = market.bench.clone();
        let ran = bench
            .send(&with_loaded_limit(&built.instructions, built.loaded_bytes))
            .unwrap_or_else(|why| panic!("{amount}: {why}"));
        let received = account_of(market, &*curve, &last.output);
        assert_eq!(ran.token_delta(&received), i128::from(last.amount_out));
        assert_eq!(ran.token_delta(&middle), stays, "{amount}");
        bench
    };
    let homeless = built(&market, with).0;
    assert!(
        matches!(&homeless, Err(Declined::Unbuildable(why)) if why.contains("dust")),
        "{:?}",
        homeless.err()
    );
    assert!(lands(&market, without, 0).holds_no_account(&middle));
    fund(&mut market, &*cpmm, &usdc, 77);
    lands(&market, with, 1);
    lands(&market, without, 0);
}

#[test]
fn a_launch_curve_quoted_in_a_token_leaves_its_atom_in_the_wallets_account() {
    let curve = &dad_venue_pumpfun::MODULE;
    a_buy_in_a_token_leaves_its_atom_in_the_wallets_account("pumpfun-usdc-mayhem", curve);
}

#[test]
fn a_pumpswap_pool_quoted_in_a_token_leaves_its_atom_in_the_wallets_account() {
    let pool = &dad_venue_pumpswap::MODULE;
    a_buy_in_a_token_leaves_its_atom_in_the_wallets_account("pumpswap-usdc", pool);
}

/// What the program itself leaves of `amount` of `input` with the trader,
/// swapped on `pool` with nothing around it.
fn left(market: &Market, pool: &dyn Pool, input: Address, amount: u64) -> i128 {
    let priced = &chain(&market.bench, &[pool], input, amount)[0];
    let mut bench = market.bench.clone();
    let req = request(
        &bench,
        pool,
        &input,
        amount,
        priced.amount_out,
        Mode::ExactIn,
    );
    let ran = swap(&mut bench, pool, &req).unwrap().ran().unwrap();
    i128::from(amount) + ran.outcome.token_delta(&ran.leg.source)
}

/// **A buy on PumpSwap that leaves an atom, alone in a route**: the pool
/// says so at the spend where the program does and not at those beside it,
/// and the route lands on each. Red without the pool's word: the `swap`
/// program holds the source to the whole spend, and refuses the route.
#[test]
fn a_pumpswap_buy_in_a_route_leaves_the_wallet_its_atom() {
    let mut market = Market::of(&["pumpswap-sol"]);
    let venue: &dyn Venue = &dad_venue_pumpswap::MODULE;
    let deploy = market.deploy(&[venue]);
    let pool = market.pool(venue);
    let (mut landed, mut with_dust) = (0, 0);
    let spends = [50_000_000, 1_234_567_890].map(|from| {
        let leaves = fed(&market, &[&*pool], WRAPPED_SOL_MINT, from, Kept::Dust);
        leaves - 2..=leaves + 2
    });
    for amount in spends.into_iter().flatten() {
        let left = left(&market, &*pool, WRAPPED_SOL_MINT, amount);
        let kept = keeps(&market, &*pool, WRAPPED_SOL_MINT, amount);
        let says = if left == 0 { Kept::Nothing } else { Kept::Dust };
        assert_eq!(kept, says, "{amount}: the program leaves {left}");
        let steps = chain(&market.bench, &[&*pool], WRAPPED_SOL_MINT, amount);
        let built = market
            .build(
                &deploy,
                &[(&[(&*pool, steps[0])], 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
            )
            .unwrap_or_else(|why| panic!("{amount}: {why}"));
        assert_eq!(built.swaps.len(), 1, "{amount}: one `swap`");
        let mut bench = market.bench.clone();
        let ran = bench
            .send(&with_loaded_limit(&built.instructions, built.loaded_bytes))
            .unwrap_or_else(|why| panic!("{amount}, which leaves {left}: {why}"));
        let received = account_of(&market, &*pool, &steps[0].output);
        assert_eq!(
            ran.token_delta(&received),
            i128::from(steps[0].amount_out),
            "{amount}: pays its quote"
        );
        let source = account_of(&market, &*pool, &WRAPPED_SOL_MINT);
        assert!(bench.holds_no_account(&source), "{amount}: closed");
        landed += 1;
        with_dust += u32::from(left > 0);
    }
    assert_eq!((landed, with_dust), (10, 2), "landed, left an atom");
}
