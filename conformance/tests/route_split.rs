//! **The two routes of a split, on the real programs.**
//!
//! Six public venues have a recorded pool of SOL and USDC. Each pair of
//! them next to each other in a ring is put on one bench, with the `swap`
//! program and a config of the two venues' rows, and a split is priced
//! there both ways: three fifths of the input on the first pool, two on
//! the second, built as one transaction of two `swap` instructions
//! ([`dad_assembler::build`]) and run as built ([`route::land`]).
//!
//! - SOL to USDC: the SOL wrapped once for both routes, the trader's
//!   account of USDC gains both quotes together, to the atom;
//! - USDC to SOL: the trader's lamports gain both quotes less the fee and
//!   the rent the build said stays out of the wallet, to the lamport, and
//!   the wrapped SOL both routes paid into is closed after.
//!
//! Each split loads within what it declares and burns under its limit;
//! only the payer signs. The second route asked one atom more than its
//! pool pays is refused, in the second `swap` instruction: at its floor,
//! or by its venue at the minimum written into its data.

use std::sync::Arc;

use dad_assembler::{BuildShape, Built, Declined, Form};
use dad_conformance::proof::is_an_error_of;
use dad_conformance::route::{chain, floor_of, land, Ask, Market};
use dad_search::route::Step;
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Pool, Venue};
use dad_wire::SwapError;

/// The venues with a recorded pool of SOL and USDC, and its case.
fn venues() -> [(&'static dyn Venue, &'static str); 6] {
    [
        (&dad_venue_meteora_dlmm::MODULE, "meteora-dlmm-sol-usdc"),
        (&dad_venue_orca_whirlpool::MODULE, "orca-whirlpool-sol-usdc"),
        (&dad_venue_raydium_clmm::MODULE, "raydium-clmm-sol-usdc"),
        (&dad_venue_raydium_cpmm::MODULE, "raydium-cpmm-sol-usdc"),
        (&dad_venue_raydium_v4::MODULE, "raydium-v4-sol-usdc"),
        (
            &dad_venue_meteora_damm_v1::MODULE,
            "meteora-damm-v1-sol-usdc",
        ),
    ]
}

/// The slippage a split is built with: none, but a basis point where a
/// venue of it keeps a minimum of its own an atom over its request's
/// (Meteora DAMM v1: its page says why). Such a split is still held to
/// pay its quotes to the atom, and is not asked one atom more.
fn slippage(venues: &[&dyn Venue]) -> u32 {
    let damm = dad_venue_meteora_damm_v1::MODULE.info().id;
    u32::from(venues.iter().any(|venue| venue.info().id == damm))
}

/// The split of `amount` of `input`, three fifths on `a`, two on `b`.
fn split(
    market: &Market,
    deploy: &dad_assembler::Deploy,
    (a, b): (&dyn Pool, &dyn Pool),
    (first, second): (Step, Step),
    ask: Ask,
) -> Result<Built, Declined> {
    let one = [(a, first)];
    let two = [(b, second)];
    market.build(
        deploy,
        &[(&one, 6_000), (&two, 4_000)],
        &ask,
        &market.bench.chain(),
    )
}

#[test]
fn a_split_pays_its_two_quotes_on_every_pair_of_venues() {
    let mut landed = 0;
    for at in 0..venues().len() {
        let (va, ca) = venues()[at];
        let (vb, cb) = venues()[(at + 1) % venues().len()];
        let pair = format!("{} and {}", va.info().name, vb.info().name);
        let mut market = Market::of(&[ca, cb]);
        let deploy = market.deploy(&[va, vb]);
        let ask = Ask {
            slippage_bps: slippage(&[va, vb]),
            ..Ask::EXACT_IN
        };
        let a: Arc<dyn Pool> = market.pool(va);
        let b: Arc<dyn Pool> = market.pool(vb);
        let (a, b): (&dyn Pool, &dyn Pool) = (&*a, &*b);
        let usdc = a.pair().other(&WRAPPED_SOL_MINT).unwrap();
        assert_eq!(b.pair().other(&WRAPPED_SOL_MINT).unwrap().mint, usdc.mint);
        let trader = market.bench.trader;
        let usdc_account = dad_token::pda::ata(&trader, &usdc.token_program, &usdc.mint).unwrap();
        let wrapped = dad_token::pda::ata(
            &trader,
            &dad_token::address::TOKEN_PROGRAM,
            &WRAPPED_SOL_MINT,
        )
        .unwrap();

        // SOL to USDC.
        let sol = 1_000_000_000;
        let steps = (
            chain(&market.bench, &[a], WRAPPED_SOL_MINT, sol * 3 / 5)[0],
            chain(&market.bench, &[b], WRAPPED_SOL_MINT, sol * 2 / 5)[0],
        );
        let built = split(&market, &deploy, (a, b), steps, ask)
            .unwrap_or_else(|why| panic!("{pair}: SOL to USDC: {why}"));
        assert_eq!(
            (built.form, built.shape, built.swaps.len()),
            (Form::Route, BuildShape::TokenExactInSplit, 2),
            "{pair}"
        );
        let wraps = built
            .instructions
            .iter()
            .filter(|ix| ix.program_id == dad_token::address::SYSTEM_PROGRAM)
            .count();
        assert_eq!(wraps, 1, "{pair}: one wrap for both routes");
        let ran = land(&market, &built, &built.instructions)
            .unwrap_or_else(|why| panic!("{pair}: SOL to USDC: {why}"));
        assert_eq!(
            ran.outcome.token_delta(&usdc_account),
            i128::from(steps.0.amount_out + steps.1.amount_out),
            "{pair}: SOL to USDC pays both quotes"
        );
        assert_eq!(ran.outcome.lamports.get(&wrapped).map(|l| l.1), Some(0));
        if ask.slippage_bps == 0 {
            second_one_atom_over(&market, &deploy, (a, b), steps, ask, &built, &pair);
        }
        landed += 1;

        // USDC to SOL, from what the trader is given.
        let held = steps.0.amount_out + steps.1.amount_out;
        market
            .bench
            .fund(&trader, &usdc.mint, &usdc.token_program, held)
            .unwrap();
        let steps = (
            chain(&market.bench, &[a], usdc.mint, held * 3 / 5)[0],
            chain(&market.bench, &[b], usdc.mint, held - held * 3 / 5)[0],
        );
        let built = split(&market, &deploy, (a, b), steps, ask)
            .unwrap_or_else(|why| panic!("{pair}: USDC to SOL: {why}"));
        let ran = land(&market, &built, &built.instructions)
            .unwrap_or_else(|why| panic!("{pair}: USDC to SOL: {why}"));
        assert!(built.rent.exact, "{pair}");
        assert_eq!(
            ran.outcome.lamport_delta(&trader),
            i128::from(steps.0.amount_out + steps.1.amount_out)
                - i128::from(ran.outcome.fee)
                - i128::from(built.rent.retained()),
            "{pair}: USDC to SOL pays both quotes"
        );
        assert_eq!(
            ran.outcome.token_delta(&usdc_account),
            -i128::from(held),
            "{pair}"
        );
        assert_eq!(ran.outcome.lamports.get(&wrapped).map(|l| l.1), Some(0));
        if ask.slippage_bps == 0 {
            second_one_atom_over(&market, &deploy, (a, b), steps, ask, &built, &pair);
        }
        landed += 1;
        println!(
            "{pair}: both ways, burnt {} of {}, loads {} as the chain counts, declared {}",
            ran.outcome.compute_units, built.compute_units, ran.loaded.chain, ran.loaded.declared
        );
    }
    println!("splits landed at their two quotes: {landed}");
    assert_eq!(landed, 2 * venues().len());
}

/// **The second route asked one atom more than its pool pays** is
/// refused in the second `swap` instruction.
fn second_one_atom_over(
    market: &Market,
    deploy: &dad_assembler::Deploy,
    pools: (&dyn Pool, &dyn Pool),
    (first, second): (Step, Step),
    ask: Ask,
    built: &Built,
    pair: &str,
) {
    let greedy = Step {
        amount_out: second.amount_out + 1,
        ..second
    };
    let over = split(market, deploy, pools, (first, greedy), ask)
        .unwrap_or_else(|why| panic!("{pair}: one atom over: {why}"));
    assert_eq!(
        floor_of(&over, 1),
        floor_of(built, 1).map(|floor| floor + 1)
    );
    let why = market
        .bench
        .clone()
        .send(&over.instructions)
        .err()
        .unwrap_or_else(|| panic!("{pair}: the second route one atom over lands"));
    let at = usize::from(over.swaps[1]);
    let at_the_floor = why.starts_with(&format!(
        "InstructionError({at}, Custom({}))",
        SwapError::ClaimBelowFloor.code()
    ));
    let the_venues = why.starts_with(&format!("InstructionError({at}, "))
        && is_an_error_of(&why, &pools.1.info().program);
    assert!(at_the_floor || the_venues, "{pair}: one atom over: {why}");
}

/// **A split over two Manifest markets of SOL and USDC**, both ways: each
/// route its own `swap` instruction on the one row of Manifest, paying
/// both quotes to the atom: two swaps of the one program in a
/// transaction. A market of a Token-2022 mint is named in its swap
/// (`manifest.rs`); this split of two plain markets is the shape itself
/// through the program.
#[test]
fn a_split_over_two_manifest_markets_pays_both_quotes() {
    let venue: &dyn Venue = &dad_venue_manifest::MODULE;
    let mut market = Market::of(&["manifest-sol-usdc", "manifest-sol-usdc-2"]);
    let deploy = market.deploy(&[venue]);
    let ask = Ask::EXACT_IN;
    let pools = market.pools(venue);
    assert_eq!(pools.len(), 2, "two markets");
    let (a, b): (&dyn Pool, &dyn Pool) = (&*pools[0], &*pools[1]);
    let usdc = a.pair().other(&WRAPPED_SOL_MINT).unwrap();
    assert_eq!(b.pair().other(&WRAPPED_SOL_MINT).unwrap().mint, usdc.mint);
    let trader = market.bench.trader;
    let usdc_account = dad_token::pda::ata(&trader, &usdc.token_program, &usdc.mint).unwrap();
    let pair = "Manifest and Manifest";

    // SOL to USDC: a tenth of one.
    let sol = 100_000_000;
    let steps = (
        chain(&market.bench, &[a], WRAPPED_SOL_MINT, sol * 3 / 5)[0],
        chain(&market.bench, &[b], WRAPPED_SOL_MINT, sol * 2 / 5)[0],
    );
    let built = split(&market, &deploy, (a, b), steps, ask)
        .unwrap_or_else(|why| panic!("{pair}: SOL to USDC: {why}"));
    assert_eq!(built.swaps.len(), 2, "{pair}: two swap instructions");
    let ran = land(&market, &built, &built.instructions)
        .unwrap_or_else(|why| panic!("{pair}: SOL to USDC: {why}"));
    assert_eq!(
        ran.outcome.token_delta(&usdc_account),
        i128::from(steps.0.amount_out + steps.1.amount_out),
        "{pair}: SOL to USDC pays both quotes"
    );
    second_one_atom_over(&market, &deploy, (a, b), steps, ask, &built, pair);

    // USDC to SOL.
    let held = steps.0.amount_out + steps.1.amount_out;
    market
        .bench
        .fund(&trader, &usdc.mint, &usdc.token_program, held)
        .unwrap();
    let steps = (
        chain(&market.bench, &[a], usdc.mint, held * 3 / 5)[0],
        chain(&market.bench, &[b], usdc.mint, held - held * 3 / 5)[0],
    );
    let built = split(&market, &deploy, (a, b), steps, ask)
        .unwrap_or_else(|why| panic!("{pair}: USDC to SOL: {why}"));
    let ran = land(&market, &built, &built.instructions)
        .unwrap_or_else(|why| panic!("{pair}: USDC to SOL: {why}"));
    assert!(built.rent.exact, "{pair}");
    assert_eq!(
        ran.outcome.lamport_delta(&trader),
        i128::from(steps.0.amount_out + steps.1.amount_out)
            - i128::from(ran.outcome.fee)
            - i128::from(built.rent.retained()),
        "{pair}: USDC to SOL pays both quotes"
    );
    second_one_atom_over(&market, &deploy, (a, b), steps, ask, &built, pair);
    println!(
        "{pair}: both ways, burnt {} of {}",
        ran.outcome.compute_units, built.compute_units
    );
}
