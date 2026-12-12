//! **The allowance a route declares suffices, and one lamport less does
//! not.**
//!
//! A `swap` instruction holds the payer's lamports to a box: where
//! neither end of the route is them, they may fall by the allowance and
//! no more, the rent the venues take in their calls. The build declares
//! it as the sum of the rent its legs take inside the swap
//! ([`dad_venue::Leg::rent_in_swap`]): what a leg's own instructions take
//! ([`dad_venue::Leg::payer_rent`]) less what its `before` pays ahead of
//! the swap ([`dad_venue::Leg::rent_ahead`]), which never reaches the
//! instruction. Where an end of the route is the payer's lamports, the
//! allowance is in that end's box: a floor lowered by it, a source's box
//! widened by it.
//!
//! The account PumpSwap and Pump.fun keep of a trader's volume is never
//! rent inside the swap: a request whose legs do not hold it has each
//! leg create it first, at the payer's cost, and the route declares no
//! allowance for it and lands, the swap taking nothing
//! ([`a_route_that_does_not_hold_the_volume_accounts_makes_them_ahead`]):
//!
//! - PumpSwap, SOL to the pool's coin, alone;
//! - Pump.fun, USDC to SOL on Raydium CPMM and SOL to the curve's coin;
//! - PumpSwap's coin to SOL and SOL to Pump.fun's coin, neither account
//!   held.
//!
//! And rent paid ahead is no room ([`rent_paid_ahead_is_no_room`]):
//! where the request reads the account absent, the leg creates it first,
//! in its `before`, and the swap takes nothing:
//!
//! - Pump.fun's coin to SOL, the route's end the payer's lamports: its
//!   floor is the least return, the route lands at its quote, and asked
//!   one lamport more, or the account's rent more, it is refused. Where
//!   the account is not held it is created ahead all the same: the floor
//!   is the least return, the route lands, and asked one lamport more it
//!   is refused;
//! - SOL to Pump.fun's coin, the route's start the payer's lamports: its
//!   box is the deposit, to the lamport;
//! - Pump.fun's coin to SOL to USDC on Raydium CPMM: Pump.fun's leg first,
//!   its SOL native, where the program holds the leg to the rate its step
//!   promised, net of the rent its call takes inside the swap alone. Its
//!   step asked the account's rent more, or a lamport less than that, is
//!   refused there, where the route's floor, on the last leg, would let
//!   it pass;
//! - PumpSwap's coin to SOL and SOL to Pump.fun's coin: an allowance of
//!   nothing, and it lands.
//!
//! Pump.fun's curve in these is `pumpfun-sol-206`, of today's length,
//! whose trade takes no rent for the curve. One of the 166 bytes before
//! the creation-slot tax takes the rent of the forty more in its trade,
//! inside the swap: room at an end of the route, and no leg before
//! another ([`a_curve_of_the_length_before_the_tax_grows_inside_the_swap`]).

use std::sync::Arc;

use dad_assembler::Form;
use dad_conformance::bench::{Chain, Without};
use dad_conformance::proof::is_an_error_of;
use dad_conformance::route::{
    allowance_of, chain, floor_of, land, payer_across_swap, source_box_of, Ask, Market,
};
use dad_search::route::Step;
use dad_token::address::{INSTRUCTIONS_SYSVAR, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{AccountMeta, Accounts, Address, Held, Pool, Venue};
use dad_wire::{SwapError, SwapView};

/// A chain, but for accounts the caller does not hold.
struct WithoutAny<'a>(Chain<'a>, Vec<Address>);

impl Accounts for WithoutAny<'_> {
    fn get(&self, key: &Address) -> Held {
        if self.1.contains(key) {
            Held::NotHeld
        } else {
            self.0.get(key)
        }
    }
}

/// The swap program's word for a claim under its floor.
fn under_its_floor(why: &str, swap: usize, program: &dad_venue::Address) -> bool {
    why.starts_with(&format!(
        "InstructionError({swap}, Custom({}))",
        SwapError::ClaimBelowFloor.code()
    )) && why.contains(&format!("Program {program} failed"))
}

/// **A route whose legs do not hold the trader's volume account**:
/// built, it creates each account ahead of the swap, at the payer's cost,
/// declares no allowance, and lands; the swap takes no rent.
#[allow(clippy::too_many_arguments)]
fn creates_them_ahead(
    market: &mut Market,
    venues: &[&dyn Venue],
    pools: &[&dyn Pool],
    input: dad_venue::Address,
    amount: u64,
    accumulators: &[dad_venue::Address],
    rent: u64,
    what: &str,
) {
    let deploy = market.deploy(venues);
    let steps = chain(&market.bench, pools, input, amount);
    let route: Vec<(&dyn Pool, _)> = pools.iter().copied().zip(steps).collect();
    let accounts = WithoutAny(market.bench.chain(), accumulators.to_vec());
    let built = market
        .build(&deploy, &[(&route, 10_000)], &Ask::EXACT_IN, &accounts)
        .unwrap_or_else(|why| panic!("{what}: declined: {why}"));
    for accumulator in accumulators {
        assert!(
            market.bench.account(accumulator).is_none(),
            "{what}: the account is not there before"
        );
    }
    assert_eq!(
        allowance_of(&built, 0),
        Some(0),
        "{what}: no allowance: the rent is paid ahead"
    );
    let landed =
        land(market, &built, &built.instructions).unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(
        payer_across_swap(market, &built, 0),
        Ok(0),
        "{what}: the swap took nothing"
    );
    for accumulator in accumulators {
        assert_eq!(
            landed.outcome.lamports.get(accumulator),
            Some(&(0, rent)),
            "{what}: made ahead"
        );
    }
}

#[test]
fn a_route_that_does_not_hold_the_volume_accounts_makes_them_ahead() {
    // PumpSwap alone.
    let mut market = Market::of(&["pumpswap-sol"]);
    let pumpswap: Arc<dyn Pool> = market.pool(&dad_venue_pumpswap::MODULE);
    let coin_pool: &dyn Pool = &*pumpswap;
    let accumulator =
        dad_venue_pumpswap::program::user_volume_accumulator(&market.bench.trader).unwrap();
    let rent = market
        .bench
        .svm
        .minimum_balance_for_rent_exemption(dad_venue_pumpswap::ACCUMULATOR_LEN);
    creates_them_ahead(
        &mut market,
        &[&dad_venue_pumpswap::MODULE],
        &[coin_pool],
        WRAPPED_SOL_MINT,
        100_000_000,
        &[accumulator],
        rent,
        "PumpSwap: SOL to its coin",
    );

    // Pump.fun second, after Raydium CPMM.
    let mut market = Market::of(&["pumpfun-sol-206", "raydium-cpmm-sol-usdc"]);
    let curve: Arc<dyn Pool> = market.pool(&dad_venue_pumpfun::MODULE);
    let cpmm: Arc<dyn Pool> = market.pool(&dad_venue_raydium_cpmm::MODULE);
    let usdc = cpmm.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let held = chain(&market.bench, &[&*cpmm], WRAPPED_SOL_MINT, 100_000_000)[0].amount_out;
    let trader = market.bench.trader;
    market
        .bench
        .fund(&trader, &usdc.mint, &usdc.token_program, held)
        .unwrap();
    let accumulator =
        dad_venue_pumpfun::program::user_volume_accumulator(&market.bench.trader).unwrap();
    let rent = market
        .bench
        .svm
        .minimum_balance_for_rent_exemption(dad_venue_pumpfun::ACCUMULATOR_LEN);
    creates_them_ahead(
        &mut market,
        &[&dad_venue_raydium_cpmm::MODULE, &dad_venue_pumpfun::MODULE],
        &[&*cpmm, &*curve],
        usdc.mint,
        held,
        &[accumulator],
        rent,
        "Pump.fun: USDC to SOL to its coin",
    );

    // PumpSwap's coin to SOL, and SOL to Pump.fun's coin.
    let mut market = Market::of(&["pumpswap-sol", "pumpfun-sol-206"]);
    let (pumpswap, curve) = both_pumps(&mut market);
    let trader = market.bench.trader;
    let accumulators = [
        dad_venue_pumpswap::program::user_volume_accumulator(&trader).unwrap(),
        dad_venue_pumpfun::program::user_volume_accumulator(&trader).unwrap(),
    ];
    let (coin, held) = pumpswap_coin_held(&mut market, &*pumpswap);
    creates_them_ahead(
        &mut market,
        &[&dad_venue_pumpswap::MODULE, &dad_venue_pumpfun::MODULE],
        &[&*pumpswap, &*curve],
        coin,
        held,
        &accumulators,
        rent,
        "PumpSwap and Pump.fun: a coin to SOL to another",
    );
}

/// PumpSwap's pool of a coin and SOL, and Pump.fun's curve, of `market`.
fn both_pumps(market: &mut Market) -> (Arc<dyn Pool>, Arc<dyn Pool>) {
    (
        market.pool(&dad_venue_pumpswap::MODULE),
        market.pool(&dad_venue_pumpfun::MODULE),
    )
}

/// The trader holds what a tenth of a SOL buys of PumpSwap's coin.
fn pumpswap_coin_held(market: &mut Market, pumpswap: &dyn Pool) -> (Address, u64) {
    let coin = pumpswap.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let held = chain(&market.bench, &[pumpswap], WRAPPED_SOL_MINT, 100_000_000)[0].amount_out;
    let trader = market.bench.trader;
    market
        .bench
        .fund(&trader, &coin.mint, &coin.token_program, held)
        .unwrap();
    (coin.mint, held)
}

/// A PumpSwap sale built for a config that has not opted out of the
/// instruction guard lands on both the recorded and source-built swap.
/// The build names the sysvar whether the wallet unwraps its proceeds or
/// receives them in an existing wrapped SOL account.
#[test]
fn a_guarded_pumpswap_sale_names_the_sysvar_and_pays_its_quote() {
    let mut market = Market::of(&["pumpswap-sol"]);
    let venue = &dad_venue_pumpswap::MODULE;
    let deploy = market.deploy(&[venue]);
    let pool = market.pool(venue);
    let (coin, held) = pumpswap_coin_held(&mut market, &*pool);
    let trader = market.bench.trader;
    let sale = chain(&market.bench, &[&*pool], coin, held)[0];
    let route = [(&*pool, sale)];

    for wrap_sol in [true, false] {
        let wsol = (!wrap_sol).then(|| {
            market
                .bench
                .fund(&trader, &WRAPPED_SOL_MINT, &TOKEN_PROGRAM, 1_000_000)
                .unwrap()
        });
        let ask = Ask {
            wrap_sol,
            ..Ask::EXACT_IN
        };
        let built = market
            .build(&deploy, &[(&route, 10_000)], &ask, &market.bench.chain())
            .unwrap();
        assert_eq!(built.form, Form::Route);
        assert_eq!(built.swaps.len(), 1);
        let swap = &built.instructions[usize::from(built.swaps[0])];
        assert_eq!(swap.program_id, deploy.program);
        assert!(
            swap.accounts
                .iter()
                .filter(|meta| meta.pubkey == INSTRUCTIONS_SYSVAR)
                .eq([&AccountMeta::new_readonly(INSTRUCTIONS_SYSVAR, false)]),
            "the swap must name one read-only Instructions sysvar"
        );
        assert!(SwapView::parse(&swap.data, swap.accounts.len())
            .unwrap()
            .ix_guard());

        let outcome = land(&market, &built, &built.instructions).unwrap().outcome;
        let paid = if let Some(wsol) = wsol {
            outcome.token_delta(&wsol)
        } else {
            assert!(built.rent.exact);
            outcome.lamport_delta(&trader)
                + i128::from(outcome.fee)
                + i128::from(built.rent.retained())
        };
        assert_eq!(paid, i128::from(sale.amount_out), "wrap_sol={wrap_sol}");
    }
}

/// **A route of one step asked `over` more than its quote is refused**:
/// by the `swap` program at its destination's floor, or by the venue at
/// the minimum the program wrote into its data.
fn refused_over(
    market: &Market,
    deploy: &dad_assembler::Deploy,
    route: &[(&dyn Pool, Step)],
    accounts: &dyn Accounts,
    over: u64,
    what: &str,
) {
    let mut greedy = route.to_vec();
    let (pool, last) = greedy.last_mut().unwrap();
    last.amount_out += over;
    let venue = pool.info().program;
    let asked = market
        .build(deploy, &[(&greedy, 10_000)], &Ask::EXACT_IN, accounts)
        .unwrap_or_else(|why| panic!("{what}: {over} over: declined: {why}"));
    let why = market
        .bench
        .clone()
        .send(&asked.instructions)
        .err()
        .unwrap_or_else(|| panic!("{what}: {over} over its quote lands"));
    let swap = usize::from(asked.swaps[0]);
    assert!(
        under_its_floor(&why, swap, &deploy.program) || is_an_error_of(&why, &venue),
        "{what}: {over} over: {why}"
    );
    println!("{what}: refused {over} over its quote");
}

/// **Rent a leg pays ahead of the swap is no room in it.** The trader's
/// volume account that Pump.fun and PumpSwap keep, which the request
/// reads absent: the leg creates it first, in its `before`, at the
/// payer's cost, and the swap takes no rent. The program measures the
/// payer across the `swap` instruction alone, and the build gives it no
/// room for that rent: not in a native end's floor, not in a native
/// start's box, not in the payer's own box.
#[test]
fn rent_paid_ahead_is_no_room() {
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
    assert!(market.bench.account(&accumulator).is_none());

    // SOL to the curve's coin: the source's box is the deposit.
    let buy = chain(&market.bench, &[curve], WRAPPED_SOL_MINT, 100_000_000);
    let route = [(curve, buy[0])];
    let built = market
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap();
    let seed = i64::try_from(buy[0].amount_in).unwrap();
    assert_eq!(
        source_box_of(&built, 0),
        Some((-seed, -seed)),
        "a buy: the source's box is the deposit"
    );
    assert_eq!(payer_across_swap(&market, &built, 0), Ok(-i128::from(seed)));
    land(&market, &built, &built.instructions).unwrap_or_else(|why| panic!("a buy: {why}"));

    // The coin back to SOL: the floor is the least return.
    let coin = curve.pair().other(&WRAPPED_SOL_MINT).unwrap();
    market
        .bench
        .fund(&trader, &coin.mint, &coin.token_program, buy[0].amount_out)
        .unwrap();
    let sale = chain(&market.bench, &[curve], coin.mint, buy[0].amount_out)[0];
    let route = [(curve, sale)];
    let accounts = market.bench.chain();
    let built = market
        .build(&deploy, &[(&route, 10_000)], &Ask::EXACT_IN, &accounts)
        .unwrap();
    assert_eq!(built.min_return, sale.amount_out);
    assert_eq!(
        floor_of(&built, 0),
        Some(sale.amount_out),
        "a sale: the floor"
    );
    // The account is made ahead of the swap, which pays the quote whole.
    let mut ahead = market.bench.clone();
    ahead
        .send(&built.instructions[..usize::from(built.swaps[0])])
        .unwrap();
    assert!(ahead.account(&accumulator).is_some(), "made ahead");
    assert_eq!(
        payer_across_swap(&market, &built, 0),
        Ok(i128::from(sale.amount_out))
    );
    land(&market, &built, &built.instructions).unwrap_or_else(|why| panic!("a sale: {why}"));
    for over in [1, rent - 1, rent] {
        refused_over(&market, &deploy, &route, &accounts, over, "a sale");
    }

    // Not held: created ahead all the same, and the swap takes nothing;
    // the floor is the least return (`route_slack.rs`: where the account
    // is there, rent the swap may take would be room).
    let unheld = Without(market.bench.chain(), accumulator);
    let built = market
        .build(&deploy, &[(&route, 10_000)], &Ask::EXACT_IN, &unheld)
        .unwrap();
    assert_eq!(
        floor_of(&built, 0),
        Some(sale.amount_out),
        "a sale, not held: the floor"
    );
    assert_eq!(
        payer_across_swap(&market, &built, 0),
        Ok(i128::from(sale.amount_out))
    );
    land(&market, &built, &built.instructions)
        .unwrap_or_else(|why| panic!("a sale, not held: {why}"));
    refused_over(&market, &deploy, &route, &unheld, 1, "a sale, not held");

    // The coin to SOL to USDC: Pump.fun's leg first, held to its rate.
    let mut market = Market::of(&["pumpfun-sol-206", "raydium-cpmm-sol-usdc"]);
    let deploy = market.deploy(&[venue, &dad_venue_raydium_cpmm::MODULE]);
    let curve: Arc<dyn Pool> = market.pool(venue);
    let cpmm: Arc<dyn Pool> = market.pool(&dad_venue_raydium_cpmm::MODULE);
    market
        .bench
        .fund(&trader, &coin.mint, &coin.token_program, buy[0].amount_out)
        .unwrap();
    let steps = chain(
        &market.bench,
        &[&*curve, &*cpmm],
        coin.mint,
        buy[0].amount_out,
    );
    let route: Vec<(&dyn Pool, Step)> = vec![(&*curve, steps[0]), (&*cpmm, steps[1])];
    let built = market
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap();
    land(&market, &built, &built.instructions)
        .unwrap_or_else(|why| panic!("the coin to SOL to USDC: {why}"));
    for over in [rent - 1, rent] {
        let mut greedy = route.clone();
        greedy[0].1.amount_out += over;
        let asked = market
            .build(
                &deploy,
                &[(&greedy, 10_000)],
                &Ask::EXACT_IN,
                &market.bench.chain(),
            )
            .unwrap_or_else(|why| panic!("its first step {over} over: declined: {why}"));
        // The route's own floor is the last step's quote, which the
        // whole pays.
        assert_eq!(floor_of(&asked, 0), Some(steps[1].amount_out));
        let why = market
            .bench
            .clone()
            .send(&asked.instructions)
            .err()
            .unwrap_or_else(|| panic!("the coin to SOL to USDC: its first step {over} over lands"));
        let swap = usize::from(asked.swaps[0]);
        assert!(
            why.starts_with(&format!("InstructionError({swap}, "))
                && (why.contains(&format!("Program {} failed", deploy.program))
                    || is_an_error_of(&why, &venue.info().program)),
            "its first step {over} over: {why}"
        );
        println!("the coin to SOL to USDC: refused, its first step {over} over its quote: {why}");
    }

    // PumpSwap's coin to SOL, and SOL to Pump.fun's coin: both accounts
    // made ahead, an allowance of nothing.
    let mut market = Market::of(&["pumpswap-sol", "pumpfun-sol-206"]);
    let deploy = market.deploy(&[&dad_venue_pumpswap::MODULE, &dad_venue_pumpfun::MODULE]);
    let (pumpswap, curve) = both_pumps(&mut market);
    let (coin, held) = pumpswap_coin_held(&mut market, &*pumpswap);
    let steps = chain(&market.bench, &[&*pumpswap, &*curve], coin, held);
    let route: Vec<(&dyn Pool, Step)> = vec![(&*pumpswap, steps[0]), (&*curve, steps[1])];
    let built = market
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap();
    assert_eq!(
        allowance_of(&built, 0),
        Some(0),
        "two Pump legs: the allowance"
    );
    assert_eq!(payer_across_swap(&market, &built, 0), Ok(0));
    land(&market, &built, &built.instructions).unwrap_or_else(|why| panic!("two Pump legs: {why}"));
}

/// **A curve of the length before the creation-slot tax grows inside the
/// swap.** `pumpfun-sol`'s account is of 166 bytes: its next trade brings
/// it to today's 206, and the program takes the rent of the forty more
/// from the trader in its call, 203,200 lamports at 5,080 a byte, beside
/// the trader's volume account the request reads absent, which the leg
/// creates ahead. That rent is room in the swap, and nothing else is:
///
/// - SOL to the curve's coin, alone: the source's box is the deposit and
///   that rent, and the payer's lamports fall across the swap by both;
/// - the coin to SOL, alone: the floor is the quote less that rent, which
///   is what reaches the payer; asked one lamport more, it is refused;
/// - the coin to SOL to USDC on Raydium CPMM: the curve's leg would
///   deliver the CPMM leg that rent less than its step, and the build
///   declines it (`unbuildable`).
#[test]
fn a_curve_of_the_length_before_the_tax_grows_inside_the_swap() {
    let mut market = Market::of(&["pumpfun-sol", "raydium-cpmm-sol-usdc"]);
    let venue = &dad_venue_pumpfun::MODULE;
    let deploy = market.deploy(&[venue, &dad_venue_raydium_cpmm::MODULE]);
    let curve: Arc<dyn Pool> = market.pool(venue);
    let curve: &dyn Pool = &*curve;
    let cpmm: Arc<dyn Pool> = market.pool(&dad_venue_raydium_cpmm::MODULE);
    let account = market.bench.account(&curve.key()).unwrap();
    assert_eq!(account.data.len(), 166);
    let rent = |len| market.bench.svm.minimum_balance_for_rent_exemption(len);
    let grows = rent(dad_venue_pumpfun::accounts::BondingCurve::LEN) - rent(166);
    assert_eq!(grows, 203_200);
    let trader = market.bench.trader;
    let accumulator = dad_venue_pumpfun::program::user_volume_accumulator(&trader).unwrap();
    assert!(market.bench.account(&accumulator).is_none());

    // SOL to the coin: the source's box is the deposit and the rent.
    let buy = chain(&market.bench, &[curve], WRAPPED_SOL_MINT, 100_000_000);
    let route = [(curve, buy[0])];
    let built = market
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap();
    let seed = i64::try_from(buy[0].amount_in).unwrap();
    let in_swap = i64::try_from(grows).unwrap();
    assert_eq!(
        source_box_of(&built, 0),
        Some((-seed - in_swap, -seed)),
        "a buy: the source's box"
    );
    assert_eq!(
        payer_across_swap(&market, &built, 0),
        Ok(-i128::from(seed + in_swap))
    );
    land(&market, &built, &built.instructions).unwrap_or_else(|why| panic!("a buy: {why}"));

    // The coin to SOL: the floor is the quote less the rent.
    let coin = curve.pair().other(&WRAPPED_SOL_MINT).unwrap();
    market
        .bench
        .fund(&trader, &coin.mint, &coin.token_program, buy[0].amount_out)
        .unwrap();
    let sale = chain(&market.bench, &[curve], coin.mint, buy[0].amount_out)[0];
    let route = [(curve, sale)];
    let accounts = market.bench.chain();
    let built = market
        .build(&deploy, &[(&route, 10_000)], &Ask::EXACT_IN, &accounts)
        .unwrap();
    assert_eq!(
        floor_of(&built, 0),
        Some(sale.amount_out - grows),
        "a sale: the floor"
    );
    assert_eq!(
        payer_across_swap(&market, &built, 0),
        Ok(i128::from(sale.amount_out - grows))
    );
    land(&market, &built, &built.instructions).unwrap_or_else(|why| panic!("a sale: {why}"));
    refused_over(&market, &deploy, &route, &accounts, 1, "a sale");

    // The coin to SOL to USDC: no leg before another.
    let steps = chain(
        &market.bench,
        &[curve, &*cpmm],
        coin.mint,
        buy[0].amount_out,
    );
    let route: Vec<(&dyn Pool, Step)> = vec![(curve, steps[0]), (&*cpmm, steps[1])];
    assert_eq!(
        market
            .build(&deploy, &[(&route, 10_000)], &Ask::EXACT_IN, &accounts)
            .err(),
        Some(dad_assembler::Declined::Unbuildable(
            "a native leg takes rent in its call before another leg"
        )),
        "the coin to SOL to USDC"
    );
}
