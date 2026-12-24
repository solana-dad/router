//! **Every public venue's leg inside a route, on the real programs.**
//!
//! Each public venue is put on a bench with one of its recorded pools
//! that trades a coin `X` against SOL, and a second pool of another
//! venue that trades SOL against a coin `Y`: Raydium CPMM's SOL and USDC,
//! or, where the venue's own pool is of SOL and USDC, PumpSwap's of a
//! coin and SOL. The `swap` program's config has a row for each of the
//! two venues, as their modules declare them ([`route::deploy`]). Five
//! routes are priced on the bench, built by `dad_assembler::build` for
//! the bench's trader with no slippage, and run as built
//! ([`route::land`]):
//!
//! 1. SOL to `X` on the venue alone, through the `swap` program: the SOL
//!    wrapped first and its account closed after;
//! 2. `Y` to SOL to `X`: the venue's leg second; and the same with the
//!    venue's step priced on half of what the leg before delivers, which
//!    the leg swaps all of, the `swap` program writing what was delivered
//!    into its data, and pays the quote of the whole;
//! 3. `X` to SOL on the venue alone, the SOL unwrapped after;
//! 4. `X` to SOL to `Y`: the venue's leg first;
//! 5. where the venue pins what a buy of `X` pays, SOL to `X` exact-out:
//!    its leg goes verbatim, at 50 basis points; it pays the output asked
//!    and spends the input quoted, to the lamport, under the most the
//!    request lets it spend.
//!
//! Each lands and pays its quote to the atom: the recipient's account of
//! a coin gains the quote, and a route that ends in SOL leaves the
//! trader's lamports up by the quote less the fee and the rent the build
//! said stays out of the wallet. The `swap` instruction holds the route's
//! destination to the least return: where the destination is the payer's
//! own lamports (a venue that pays native SOL), to that less the rent the
//! venue's call takes inside the instruction, the payer having one change
//! of lamports. What that call takes is measured: the payer's lamports
//! across the `swap` instruction alone, what runs before it sent first
//! ([`route::payer_across_swap`]). Rent a leg pays ahead of the swap, in
//! its `before` (the account Pump.fun and PumpSwap keep of a trader's
//! volume, created first where the request reads it absent), never
//! reaches the instruction and is no room in it. So too the source, where
//! it is the payer's lamports: exact-in, the deposit and that rent;
//! exact-out, the most the request lets it spend and that rent. And where
//! neither end is native SOL, the payer's own box lets its lamports fall
//! by that rent and no more. The same route asked for one
//! atom more than its last step pays is refused, by the `swap` program at
//! its floor or by the venue at the minimum the program wrote into its
//! data: also where its end is native. The
//! account of wrapped SOL the route made is closed after it. The `swap`
//! instruction burns no more than the build declares for it, and the
//! transaction no more than its limit; the bytes it loads are within what
//! it declares.

use std::sync::Arc;

use dad_assembler::{Built, Form};
use dad_conformance::proof::is_an_error_of;
use dad_conformance::route::{
    self, allowance_of, chain, declared_envelope, floor_of, land, own_burn, payer_across_swap,
    source_box_of, step, Ask, Landed, Market,
};
use dad_search::route::Step;
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::{Address, Mode, Pool, Venue};
use dad_wire::SwapError;

/// Each public venue, and the recorded case of one of its pools of SOL.
fn venues() -> [(&'static dyn Venue, &'static str); 19] {
    [
        (&dad_venue_byreal::MODULE, "byreal-sol-usd1"),
        (&dad_venue_deriverse::MODULE, "deriverse-sol-usdc"),
        (&dad_venue_dlmm_pro::MODULE, "dlmm-pro-sol-usdc"),
        (&dad_venue_gavel::MODULE, "gavel-deep"),
        (&dad_venue_manifest::MODULE, "manifest-sol-usdc"),
        (&dad_venue_heaven::MODULE, "heaven-sol"),
        (
            &dad_venue_meteora_damm_v1::MODULE,
            "meteora-damm-v1-sol-usdc",
        ),
        (
            &dad_venue_meteora_damm_v2::MODULE,
            "meteora-damm-v2-dynamic-fee",
        ),
        (&dad_venue_meteora_dbc::MODULE, "meteora-dbc-sol"),
        (&dad_venue_meteora_dlmm::MODULE, "meteora-dlmm-sol-usdc"),
        (&dad_venue_moonit::MODULE, "moonit-flat"),
        (&dad_venue_orca_whirlpool::MODULE, "orca-whirlpool-sol-usdc"),
        (&dad_venue_pancakeswap::MODULE, "pancakeswap-sol-usdc"),
        // A curve of today's length: one of 166 bytes takes the rent of
        // the forty more in a trade, and its sale is no leg before another
        // (`route_allowance.rs`).
        (&dad_venue_pumpfun::MODULE, "pumpfun-sol-206"),
        (&dad_venue_pumpswap::MODULE, "pumpswap-sol"),
        (&dad_venue_raydium_clmm::MODULE, "raydium-clmm-sol-usdc"),
        (&dad_venue_raydium_cpmm::MODULE, "raydium-cpmm-sol-usdc"),
        (
            &dad_venue_raydium_launchlab::MODULE,
            "raydium-launchlab-creator-fee",
        ),
        (&dad_venue_raydium_v4::MODULE, "raydium-v4-sol-usdc"),
    ]
}

/// **The slippage a route through `venue` is built with**: none, but
/// where the venue's leg keeps a minimum of its own an atom over what its
/// request asks (Meteora DAMM v1, whose program holds the minimum to what
/// the pool's reserve released, which can be an atom over what the
/// trader receives; its page says so): a request at exactly its quote may
/// be refused there, and one a basis point under it runs. Such a route is
/// still held to pay its quote to the atom; it is not asked one atom
/// more.
fn slippage(venue: &dyn Venue) -> u32 {
    u32::from(venue.info().id == dad_venue_meteora_damm_v1::MODULE.info().id)
}

/// What a route of SOL is fed: a tenth of one.
const SOL: u64 = 100_000_000;

/// The USDC mint.
const USDC: Address = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");

/// The trader's associated account of `mint`, under `pool`'s side of it.
fn account_of(market: &Market, pool: &dyn Pool, mint: &Address) -> Address {
    let side = pool.pair().side(mint).expect("a side of the pool");
    dad_token::pda::ata(&market.bench.trader, &side.token_program, mint).unwrap()
}

/// What one route did, for the tally.
struct Ran {
    what: String,
    burnt: u64,
    declared: u32,
    loaded: route::Loaded,
}

/// **Builds `steps` on `pools`, lands it, and holds it to its quote.**
fn holds(
    market: &Market,
    deploy: &dad_assembler::Deploy,
    pools: &[&dyn Pool],
    steps: &[Step],
    ask: Ask,
    what: &str,
) -> Ran {
    let route: Vec<(&dyn Pool, Step)> = pools.iter().copied().zip(steps.iter().copied()).collect();
    let built = market
        .build(deploy, &[(&route, 10_000)], &ask, &market.bench.chain())
        .unwrap_or_else(|why| panic!("{what}: declined: {why}"));
    assert_eq!(built.form, Form::Route, "{what}");
    let Landed { outcome, loaded } =
        land(market, &built, &built.instructions).unwrap_or_else(|why| panic!("{what}: {why}"));
    let last = steps.last().unwrap();
    let last_pool = *pools.last().unwrap();
    let trader = market.bench.trader;
    // What the payer's lamports did across the swap instruction alone.
    let across = payer_across_swap(market, &built, 0).unwrap_or_else(|why| panic!("{what}: {why}"));
    let first = steps[0];
    let native_in = pools[0]
        .pair()
        .side(&first.input)
        .is_some_and(|side| side.native);
    let native_end = last_pool
        .pair()
        .side(&last.output)
        .is_some_and(|side| side.native);
    // What it paid.
    if last.output == WRAPPED_SOL_MINT {
        let rent = built.rent;
        assert!(rent.exact, "{what}: the rent is known");
        assert_eq!(
            outcome.lamport_delta(&trader),
            i128::from(last.amount_out) - i128::from(outcome.fee) - i128::from(rent.retained()),
            "{what}: the SOL it paid"
        );
    } else {
        let to = account_of(market, last_pool, &last.output);
        match ask.mode {
            Mode::ExactIn => assert_eq!(
                outcome.token_delta(&to),
                i128::from(last.amount_out),
                "{what}: what it paid"
            ),
            Mode::ExactOut => {
                // The output asked, to the atom, for the input quoted, to
                // the lamport, under the most the request lets it spend.
                assert_eq!(
                    outcome.token_delta(&to),
                    i128::from(last.amount_out),
                    "{what}: what it paid"
                );
                assert_eq!(first.input, WRAPPED_SOL_MINT, "{what}");
                assert_eq!(
                    built.max_amount_in,
                    dad_venue::max_in(first.amount_in, ask.slippage_bps),
                    "{what}: the most it may spend"
                );
                // The program holds the source to that most: where the
                // source is the payer's own lamports, and the rent the
                // venue's call takes inside the swap, which is what the
                // payer lost there beyond what the swap spent; not what
                // its leg paid ahead.
                let taken = if native_in {
                    assert_eq!(pools.len(), 1, "{what}: a native start of one step");
                    -across - i128::from(first.amount_in)
                } else {
                    0
                };
                assert!(taken >= 0, "{what}: the payer gained {taken} in the swap");
                let cap = i64::try_from(i128::from(built.max_amount_in) + taken).unwrap();
                assert_eq!(source_box_of(&built, 0), Some((-cap, 0)), "{what}: the box");
                let rent = built.rent;
                assert!(rent.exact, "{what}: the rent is known");
                assert_eq!(
                    outcome.lamport_delta(&trader),
                    -(i128::from(first.amount_in)
                        + i128::from(outcome.fee)
                        + i128::from(rent.retained())),
                    "{what}: what it spent"
                );
            }
        }
    }
    // Wrapped SOL: the trader's account of it is not left behind.
    let wrapped = dad_token::pda::ata(
        &trader,
        &dad_token::address::TOKEN_PROGRAM,
        &WRAPPED_SOL_MINT,
    )
    .unwrap();
    // A venue that takes native SOL itself has none named.
    let native = pools.iter().any(|pool| {
        pool.pair()
            .side(&WRAPPED_SOL_MINT)
            .is_some_and(|side| side.native)
    });
    match outcome.lamports.get(&wrapped) {
        Some((_, after)) => assert_eq!(*after, 0, "{what}: the wrapped SOL account is closed"),
        None => assert!(native, "{what}: no wrapped SOL, and no venue of native SOL"),
    }
    // The swap's own burn.
    let own = own_burn(&outcome.logs, &deploy.program, 0)
        .unwrap_or_else(|| panic!("{what}: the swap logged no units"));
    let envelope = declared_envelope(&market.bench, &built, 0);
    assert!(
        own <= envelope,
        "{what}: the swap instruction burnt {own}, declared {envelope}"
    );
    assert!(outcome.compute_units <= u64::from(built.compute_units));
    // The floor the swap holds its destination to: the least return, and
    // where the destination is the payer's own lamports, that less the
    // rent the venue's call takes inside the swap (the payer has one
    // change of lamports), which is what the payer received there short
    // of what the route paid; not what its leg paid ahead.
    if ask.mode == Mode::ExactIn {
        assert_eq!(
            built.min_return,
            dad_venue::min_out(last.amount_out, ask.slippage_bps),
            "{what}"
        );
    }
    let taken = if native_end {
        assert_eq!(pools.len(), 1, "{what}: a native end after one step");
        i128::from(last.amount_out) - across
    } else {
        0
    };
    assert!(taken >= 0, "{what}: the payer gained {taken} in the swap");
    assert_eq!(
        floor_of(&built, 0).map(i128::from),
        Some(i128::from(built.min_return) - taken),
        "{what}: the floor"
    );
    // Exact-in from the payer's own lamports: the deposit, and the rent
    // the venue's call takes inside the swap.
    if native_in && ask.mode == Mode::ExactIn {
        assert_eq!(pools.len(), 1, "{what}: a native start of one step");
        let seed = i128::from(first.amount_in);
        let taken = -across - seed;
        assert!(taken >= 0, "{what}: the payer gained {taken} in the swap");
        assert_eq!(
            source_box_of(&built, 0).map(|(lo, hi)| (i128::from(lo), i128::from(hi))),
            Some((-seed - taken, -seed)),
            "{what}: the source's box"
        );
    }
    // No end native: the payer's own box, the rent the venues' calls take
    // inside the swap, which is all its lamports did there (a native leg
    // in the middle takes from them what the program unwrapped into them).
    if !native_in && !native_end {
        assert!(across <= 0, "{what}: the payer gained {across} in the swap");
        assert_eq!(
            allowance_of(&built, 0).map(i128::from),
            Some(-across),
            "{what}: the payer's box"
        );
    }
    if ask.mode == Mode::ExactIn && ask.slippage_bps == 0 {
        one_atom_over(market, deploy, &route, ask, &built, what);
    }
    Ran {
        what: what.to_string(),
        burnt: outcome.compute_units,
        declared: built.compute_units,
        loaded,
    }
}

/// **The same route asked one atom more than its last step pays** is
/// refused: by the `swap` program at the floor of its destination, or by
/// the last venue's program at the minimum the `swap` program wrote into
/// its data.
///
/// Also where the route ends in native SOL paid to the payer: the floor
/// of the payer's lamports is lowered by the rent the venue's call takes
/// inside the swap alone, which the swap takes, so one atom more than the
/// quote is one atom over what reaches them. Rent its leg paid ahead
/// lowers it by nothing.
fn one_atom_over(
    market: &Market,
    deploy: &dad_assembler::Deploy,
    route: &[(&dyn Pool, Step)],
    ask: Ask,
    built: &Built,
    what: &str,
) {
    let floor = floor_of(built, 0).unwrap_or_else(|| panic!("{what}: no floor"));
    let mut greedy = route.to_vec();
    let (pool, last) = greedy.last_mut().unwrap();
    last.amount_out += 1;
    let venue = pool.info().program;
    let over = market
        .build(deploy, &[(&greedy, 10_000)], &ask, &market.bench.chain())
        .unwrap_or_else(|why| panic!("{what}: one atom over: declined: {why}"));
    assert_eq!(floor_of(&over, 0), Some(floor + 1), "{what}");
    let why = market
        .bench
        .clone()
        .send(&over.instructions)
        .err()
        .unwrap_or_else(|| panic!("{what}: one atom over its quote lands"));
    let swap = usize::from(over.swaps[0]);
    let at_the_floor = why.starts_with(&format!("InstructionError({swap}, Custom({}))", {
        SwapError::ClaimBelowFloor.code()
    })) && why.contains(&format!("Program {} failed", deploy.program));
    // Gavel reports a failed minimum as a builtin error, not a custom code.
    let gavel_minimum = venue == dad_venue_gavel::MODULE.info().program
        && why == format!(
            "InstructionError({swap}, InvalidArgument) | Program {venue} failed: invalid program argument"
        );
    assert!(
        at_the_floor || is_an_error_of(&why, &venue) || gavel_minimum,
        "{what}: one atom over: {why}"
    );
}

/// The most of `held` of `mint`, halved until `pool` prices it.
fn sellable(market: &Market, pool: &dyn Pool, mint: Address, held: u64) -> u64 {
    let mut amount = held;
    while dad_conformance::proof::quote(
        &market.bench,
        pool,
        &mint,
        amount,
        Mode::ExactIn,
        dad_venue::Walk::WIDEST,
    )
    .is_err()
    {
        assert!(amount > 1, "{}: prices no sale of {mint}", pool.key());
        amount /= 2;
    }
    amount
}

#[test]
fn every_venues_leg_inside_a_route_pays_its_quote() {
    let mut ran: Vec<Ran> = Vec::new();
    let mut exact_out = 0;
    let mut fed: Vec<u64> = Vec::new();
    for (venue, case) in venues() {
        let name = venue.info().name;
        println!("{name}: {case}");
        let mut market = Market::of(&[case]);
        let own = market.pool(venue);
        let x = own
            .pair()
            .other(&WRAPPED_SOL_MINT)
            .expect("a pool of SOL")
            .mint;
        let (connector, connector_case): (&dyn Venue, &str) = if x == USDC {
            (&dad_venue_pumpswap::MODULE, "pumpswap-sol")
        } else {
            (&dad_venue_raydium_cpmm::MODULE, "raydium-cpmm-sol-usdc")
        };
        market = Market::of(&[case, connector_case]);
        let deploy = market.deploy(&[venue, connector]);
        let exact_in = Ask {
            slippage_bps: slippage(venue),
            ..Ask::EXACT_IN
        };
        let own: Arc<dyn Pool> = market.pool(venue);
        let other: Arc<dyn Pool> = market.pool(connector);
        let y = other.pair().other(&WRAPPED_SOL_MINT).unwrap().mint;
        let (own, other): (&dyn Pool, &dyn Pool) = (&*own, &*other);

        // 1. SOL to X, alone.
        let one = chain(&market.bench, &[own], WRAPPED_SOL_MINT, SOL);
        ran.push(holds(
            &market,
            &deploy,
            &[own],
            &one,
            exact_in,
            &format!("{name}: SOL to X"),
        ));
        // 5. The same exact-out, where the venue pins a buy of X.
        let pins = venue.info().pins_output;
        let buys_base = own.pair().quote.mint == WRAPPED_SOL_MINT;
        if (buys_base && pins.buy) || (!buys_base && pins.sell) {
            let asked = one[0].amount_out / 2;
            let pinned = step(&market.bench, own, WRAPPED_SOL_MINT, asked, Mode::ExactOut);
            ran.push(holds(
                &market,
                &deploy,
                &[own],
                &[pinned],
                Ask {
                    mode: Mode::ExactOut,
                    slippage_bps: 50,
                    wrap_sol: true,
                },
                &format!("{name}: SOL to X, exact-out"),
            ));
            exact_out += 1;
        }

        // The trader holds X and Y from here on.
        let trader = market.bench.trader;
        let held_x = one[0].amount_out;
        let y_side = other.pair().side(&y).unwrap();
        let x_side = own.pair().side(&x).unwrap();
        let held_y = chain(&market.bench, &[other], WRAPPED_SOL_MINT, SOL)[0].amount_out;
        market
            .bench
            .fund(&trader, &x, &x_side.token_program, held_x)
            .unwrap();
        market
            .bench
            .fund(&trader, &y, &y_side.token_program, held_y)
            .unwrap();

        // 2. Y to SOL to X: the venue's leg second.
        let two = chain(&market.bench, &[other, own], y, held_y);
        ran.push(holds(
            &market,
            &deploy,
            &[other, own],
            &two,
            exact_in,
            &format!("{name}: Y to SOL to X"),
        ));
        // 2b. The same, the venue's leg priced on a hundredth less than
        // the leg before it delivers: it swaps all of it only where the
        // `swap` program writes what was delivered into its data.
        fed.push(fed_what_was_delivered(
            &market,
            &deploy,
            (other, own),
            (y, held_y),
            &format!("{name}: Y to SOL to X, priced on less"),
        ));

        // 3. X to SOL, alone: as much of what SOL bought as the pool
        // takes back (a young curve holds less SOL than it was not paid
        // here: the bench's buys ran on copies).
        let sold = sellable(&market, own, x, held_x);
        let three = chain(&market.bench, &[own], x, sold);
        ran.push(holds(
            &market,
            &deploy,
            &[own],
            &three,
            exact_in,
            &format!("{name}: X to SOL"),
        ));
        // 4. X to SOL to Y: the venue's leg first.
        let four = chain(&market.bench, &[own, other], x, sold);
        ran.push(holds(
            &market,
            &deploy,
            &[own, other],
            &four,
            exact_in,
            &format!("{name}: X to SOL to Y"),
        ));
    }
    for r in &ran {
        println!(
            "{:<48} burnt {:>7} of {:>7} ({:>3}% of the limit); loads {:>9} as the chain counts, \
             {:>9} as the bench does, declared {:>9}",
            r.what,
            r.burnt,
            r.declared,
            r.burnt * 100 / u64::from(r.declared),
            r.loaded.chain,
            r.loaded.runtime,
            r.loaded.declared,
        );
    }
    let pinning = venues()
        .iter()
        .filter(|(venue, _)| {
            let pins = venue.info().pins_output;
            pins.buy || pins.sell
        })
        .count();
    println!(
        "routes landed at their quote: {} ({} venues, 4 routes each, {exact_out} exact-out)",
        ran.len(),
        venues().len()
    );
    println!(
        "legs second fed all the leg before delivered, priced on less: {}",
        fed.len()
    );
    assert_eq!(ran.len(), 4 * venues().len() + exact_out);
    assert_eq!(fed.len(), venues().len());
    // Every venue that pins an output pins a buy of its coin here.
    assert_eq!((exact_out, pinning), (14, 14));
}

/// **A leg second in a route is fed what the leg before it delivered**:
/// `first` swaps `amount` of `input` to SOL, and `second`'s step is
/// priced on a hundredth less than that delivers. The `swap` program
/// writes the running input into the second leg's data
/// (`Leg::amount_in_at`), so the leg swaps all of it: the trader receives
/// what `second` pays for the whole, more than its step was priced at. A
/// leg that kept its own number would pay the lesser quote and leave the
/// rest in the middle. The route is built at 100 basis points: the
/// program holds each leg to the rate its step promised, less the
/// slippage, and a pool pays a worse rate for more. What this returns is
/// the whole's quote.
fn fed_what_was_delivered(
    market: &Market,
    deploy: &dad_assembler::Deploy,
    (first, second): (&dyn Pool, &dyn Pool),
    (input, amount): (Address, u64),
    what: &str,
) -> u64 {
    let ask = Ask {
        slippage_bps: 100,
        ..Ask::EXACT_IN
    };
    let one = step(&market.bench, first, input, amount, Mode::ExactIn);
    let delivered = one.amount_out;
    let less = step(
        &market.bench,
        second,
        WRAPPED_SOL_MINT,
        delivered - delivered / 100,
        Mode::ExactIn,
    );
    let whole = dad_conformance::proof::quote(
        &market.bench,
        second,
        &WRAPPED_SOL_MINT,
        delivered,
        Mode::ExactIn,
        dad_venue::Walk::WIDEST,
    )
    .unwrap_or_else(|why| panic!("{what}: {why:?}"))
    .amount;
    assert!(whole > less.amount_out, "{what}: the whole pays more");
    let route = [(first, one), (second, less)];
    let built = market
        .build(deploy, &[(&route, 10_000)], &ask, &market.bench.chain())
        .unwrap_or_else(|why| panic!("{what}: declined: {why}"));
    let ran =
        land(market, &built, &built.instructions).unwrap_or_else(|why| panic!("{what}: {why}"));
    let to = account_of(market, second, &less.output);
    assert_eq!(
        ran.outcome.token_delta(&to),
        i128::from(whole),
        "{what}: paid what all it was fed buys"
    );
    whole
}

/// **A Manifest market of a Token-2022 coin, through the `swap`
/// program**: SOL to the coin and the coin back to SOL, each alone, land
/// and pay their quote. The swap names the coin's mint, as the program
/// requires (mainnet answers `IncorrectAccount`, 17, to a build without
/// it), and the trader, writable, pays the block the market
/// grows by (it holds one free block of the two a swap needs). The book's
/// spread is too wide for the four routes above.
#[test]
fn a_manifest_market_of_a_token_2022_coin_lands_through_the_swap_program() {
    let venue: &dyn Venue = &dad_venue_manifest::MODULE;
    let mut market = Market::of(&["manifest-t22-sol"]);
    let deploy = market.deploy(&[venue]);
    let own: Arc<dyn Pool> = market.pool(venue);
    let own: &dyn Pool = &*own;
    let x = own.pair().other(&WRAPPED_SOL_MINT).unwrap();
    assert_eq!(x.token_program, dad_token::address::TOKEN_2022_PROGRAM);
    let one = chain(&market.bench, &[own], WRAPPED_SOL_MINT, SOL);
    let a = holds(
        &market,
        &deploy,
        &[own],
        &one,
        Ask::EXACT_IN,
        "Manifest 2022: SOL to X",
    );
    let trader = market.bench.trader;
    market
        .bench
        .fund(&trader, &x.mint, &x.token_program, one[0].amount_out)
        .unwrap();
    let sold = sellable(&market, own, x.mint, one[0].amount_out);
    let three = chain(&market.bench, &[own], x.mint, sold);
    let b = holds(
        &market,
        &deploy,
        &[own],
        &three,
        Ask::EXACT_IN,
        "Manifest 2022: X to SOL",
    );
    for r in [a, b] {
        println!("{}: burnt {} of {}", r.what, r.burnt, r.declared);
    }
}

/// **JupLend inside a route, through the `swap` program.** Its priced pools
/// trade no SOL, so each is the second step after a pool of SOL and USDC,
/// and the first before it: both ways land and pay their quote to the atom.
#[test]
fn juplend_goes_beside_a_pool_of_sol() {
    let venue: &dyn Venue = &dad_venue_juplend::MODULE;
    let connector: &dyn Venue = &dad_venue_raydium_cpmm::MODULE;
    let mut ran = 0;
    for case in [
        "juplend-asym",
        "juplend-debt",
        "juplend-jupusd",
        "juplend-usdg",
    ] {
        let mut market = Market::of(&[case, "raydium-cpmm-sol-usdc"]);
        let deploy = market.deploy(&[venue, connector]);
        let own: Arc<dyn Pool> = market.pool(venue);
        let other: Arc<dyn Pool> = market.pool(connector);
        let (own, other): (&dyn Pool, &dyn Pool) = (&*own, &*other);
        let x = own.pair().other(&USDC).expect("a pool of USDC");
        let there = chain(&market.bench, &[other, own], WRAPPED_SOL_MINT, SOL);
        let a = holds(
            &market,
            &deploy,
            &[other, own],
            &there,
            Ask::EXACT_IN,
            &format!("{case}: SOL to USDC to X"),
        );
        let held = there[1].amount_out;
        let trader = market.bench.trader;
        market
            .bench
            .fund(&trader, &x.mint, &x.token_program, held)
            .unwrap();
        let back = chain(&market.bench, &[own, other], x.mint, held);
        let b = holds(
            &market,
            &deploy,
            &[own, other],
            &back,
            Ask::EXACT_IN,
            &format!("{case}: X to USDC to SOL"),
        );
        for r in [a, b] {
            println!("{}: burnt {} of {}", r.what, r.burnt, r.declared);
            ran += 1;
        }
    }
    assert_eq!(ran, 8, "routes");
}

/// **Archer, whose program counts its amounts in lots, with a row of the
/// `swap` program.** On the recorded SOL/USDC market a lot of SOL is
/// 1,000,000 lamports. A route writes the atoms it feeds a leg into the
/// leg's data: written over SOL's lots, they asked the program for a
/// million times the input, and the token program refused the transfer
/// (custom 1); written over the floor, they asked for a million times the
/// output (custom 703). And a swap leaves atoms of its input below a lot,
/// where a route holds its source to all of it. So an Archer leg names no
/// place for its input and goes alone, as its own instruction, row or not:
/// both ways land and pay their quote. A route of two steps through it is
/// declined, not sent.
#[test]
fn archer_goes_alone_also_with_a_row() {
    let venue: &dyn Venue = &dad_venue_archer::MODULE;
    let connector: &dyn Venue = &dad_venue_pumpswap::MODULE;
    let mut market = Market::of(&["archer-sol-usdc", "pumpswap-sol"]);
    let deploy = market.deploy(&[venue, connector]);
    let own: Arc<dyn Pool> = market.pool(venue);
    let own: &dyn Pool = &*own;
    let other: Arc<dyn Pool> = market.pool(connector);
    let other: &dyn Pool = &*other;
    let trader = market.bench.trader;
    let usdc = own.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let usdc_account = account_of(&market, own, &usdc.mint);

    // SOL to USDC.
    let one = chain(&market.bench, &[own], WRAPPED_SOL_MINT, SOL);
    let route = [(own, one[0])];
    let built = market
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap_or_else(|why| panic!("SOL to USDC: declined: {why}"));
    assert_eq!(built.form, Form::Direct, "SOL to USDC");
    let ran = land(&market, &built, &built.instructions)
        .unwrap_or_else(|why| panic!("SOL to USDC: {why}"));
    assert_eq!(
        ran.outcome.token_delta(&usdc_account),
        i128::from(one[0].amount_out),
        "SOL to USDC pays its quote"
    );

    // USDC to SOL.
    market
        .bench
        .fund(&trader, &usdc.mint, &usdc.token_program, one[0].amount_out)
        .unwrap();
    let three = chain(&market.bench, &[own], usdc.mint, one[0].amount_out);
    let route = [(own, three[0])];
    let built = market
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain(),
        )
        .unwrap_or_else(|why| panic!("USDC to SOL: declined: {why}"));
    assert_eq!(built.form, Form::Direct, "USDC to SOL");
    let ran = land(&market, &built, &built.instructions)
        .unwrap_or_else(|why| panic!("USDC to SOL: {why}"));
    assert!(built.rent.exact);
    assert_eq!(
        ran.outcome.lamport_delta(&trader),
        i128::from(three[0].amount_out)
            - i128::from(ran.outcome.fee)
            - i128::from(built.rent.retained()),
        "USDC to SOL pays its quote"
    );

    // Y to SOL to USDC, Archer second: declined.
    let y = other.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let held_y = chain(&market.bench, &[other], WRAPPED_SOL_MINT, SOL)[0].amount_out;
    market
        .bench
        .fund(&trader, &y.mint, &y.token_program, held_y)
        .unwrap();
    let two = chain(&market.bench, &[other, own], y.mint, held_y);
    let route = [(other, two[0]), (own, two[1])];
    assert!(market
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &market.bench.chain()
        )
        .is_err());
}

/// **FluxBeam, whose program can leave atoms of the input with the
/// trader**: it takes back the least input that keeps its product, so the
/// route lets its source keep them (`Pool::keeps_input`). SOL to the coin,
/// the coin after another leg, the coin to SOL and the coin to SOL to
/// another go through the `swap` program and pay their quote.
#[test]
fn fluxbeam_goes_through_the_swap_program_each_way() {
    let venue: &dyn Venue = &dad_venue_fluxbeam::MODULE;
    let connector: &dyn Venue = &dad_venue_raydium_cpmm::MODULE;
    let mut market = Market::of(&["fluxbeam-deep", "raydium-cpmm-sol-usdc"]);
    let deploy = market.deploy(&[venue, connector]);
    let own: Arc<dyn Pool> = market.pool(venue);
    let own: &dyn Pool = &*own;
    let other: Arc<dyn Pool> = market.pool(connector);
    let other: &dyn Pool = &*other;
    let trader = market.bench.trader;
    let x = own.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let y = other.pair().other(&WRAPPED_SOL_MINT).unwrap();

    // SOL to X, through the swap program.
    let one = chain(&market.bench, &[own], WRAPPED_SOL_MINT, SOL);
    let r = holds(
        &market,
        &deploy,
        &[own],
        &one,
        Ask::EXACT_IN,
        "FluxBeam: SOL to X",
    );
    println!("{}: burnt {} of {}", r.what, r.burnt, r.declared);

    // Y to SOL to X: FluxBeam second, fed what the leg before delivered.
    let held_y = chain(&market.bench, &[other], WRAPPED_SOL_MINT, SOL)[0].amount_out;
    market
        .bench
        .fund(&trader, &y.mint, &y.token_program, held_y)
        .unwrap();
    let two = chain(&market.bench, &[other, own], y.mint, held_y);
    let r = holds(
        &market,
        &deploy,
        &[other, own],
        &two,
        Ask::EXACT_IN,
        "FluxBeam: Y to SOL to X",
    );
    println!("{}: burnt {} of {}", r.what, r.burnt, r.declared);

    // X to SOL and X to SOL to Y: X's atoms are the many of the pool.
    let held_x = one[0].amount_out;
    market
        .bench
        .fund(&trader, &x.mint, &x.token_program, held_x)
        .unwrap();
    let sold = sellable(&market, own, x.mint, held_x);
    for (pools, what) in [
        (vec![own], "FluxBeam: X to SOL"),
        (vec![own, other], "FluxBeam: X to SOL to Y"),
    ] {
        let steps = chain(&market.bench, &pools, x.mint, sold);
        let r = holds(&market, &deploy, &pools, &steps, Ask::EXACT_IN, what);
        println!("{}: burnt {} of {}", r.what, r.burnt, r.declared);
    }
}

/// **A pool inside its rate limiter's window, through the `swap` program
/// each way**: Meteora DAMM v2's, the window written open at the bench's
/// point. SOL to the coin under the limiter's reference amount, on it and
/// over it, the coin after another leg, and the coin to SOL, alone and
/// before another leg, pay their quote and are refused an atom more.
#[test]
fn a_rate_limited_pool_goes_through_the_swap_program_each_way() {
    /// Where the pool's account says when it opened.
    const OPENED_AT: usize = 472;
    let venue: &dyn Venue = &dad_venue_meteora_damm_v2::MODULE;
    let connector: &dyn Venue = &dad_venue_raydium_cpmm::MODULE;
    let mut market = Market::of(&["meteora-damm-v2-rate-limiter", "raydium-cpmm-sol-usdc"]);
    let deploy = market.deploy(&[venue, connector]);
    let key = market.pool(venue).key();
    let now = market.bench.clock().unix_timestamp;
    let mut account = market.bench.account(&key).unwrap();
    account.data[OPENED_AT..OPENED_AT + 8].copy_from_slice(&now.to_le_bytes());
    market.bench.svm.set_account(key, account).unwrap();
    let fee = dad_venue_meteora_damm_v2::accounts::PoolState::decode(
        &market.bench.account(&key).unwrap().data,
    )
    .unwrap()
    .base_fee;
    let (lasts, _) = fee.second_factor_halves();
    assert!(
        fee.mode == 2 && lasts > 0,
        "a rate limiter, its window open"
    );
    let reference = fee.third_factor;

    let own: Arc<dyn Pool> = market.pool(venue);
    let own: &dyn Pool = &*own;
    let other: Arc<dyn Pool> = market.pool(connector);
    let other: &dyn Pool = &*other;
    let trader = market.bench.trader;
    let x = own.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let y = other.pair().other(&WRAPPED_SOL_MINT).unwrap();
    let mut held_x = 0;
    for amount in [reference / 10, reference, reference + 1, reference * 5] {
        let one = chain(&market.bench, &[own], WRAPPED_SOL_MINT, amount);
        let what = format!("rate limiter: {amount} of SOL to X");
        holds(&market, &deploy, &[own], &one, Ask::EXACT_IN, &what);
        held_x = one[0].amount_out;
    }
    let held_y = chain(&market.bench, &[other], WRAPPED_SOL_MINT, reference * 2)[0].amount_out;
    for (mint, amount) in [(&y, held_y), (&x, held_x)] {
        market
            .bench
            .fund(&trader, &mint.mint, &mint.token_program, amount)
            .unwrap();
    }
    for (pools, input, amount, what) in [
        (
            vec![other, own],
            y.mint,
            held_y,
            "rate limiter: Y to SOL to X",
        ),
        (vec![own], x.mint, held_x, "rate limiter: X to SOL"),
        (
            vec![own, other],
            x.mint,
            held_x,
            "rate limiter: X to SOL to Y",
        ),
    ] {
        let steps = chain(&market.bench, &pools, input, amount);
        holds(&market, &deploy, &pools, &steps, Ask::EXACT_IN, what);
    }
}
