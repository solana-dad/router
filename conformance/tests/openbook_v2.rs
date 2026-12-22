//! **The OpenBook V2 module against OpenBook V2's program.**
//!
//! Five recorded markets: a deep book, one with a taker fee, one of a tight
//! spread, one that pays its makers a rebate, and one with orders on one
//! side alone. The module quotes and builds, and the program runs what it
//! built: what reaches the trader is the quote, to the atom, and what
//! leaves is the lots filled and no more. Asked for more than the book
//! gives, the build on chain fills what it can and succeeds: no leg alone
//! holds a floor.
//!
//! The rest is written on the deep book and run by the program: expired
//! orders on the way, a heap with no room, a market expired or whose admin
//! signs.

use std::sync::Arc;

use dad_conformance::bench::{wallet, WALLETS};
use dad_conformance::proof::{
    holds, names, quote, recorded, request, swap, trades_by_its_bytes, unaccounted,
};
use dad_conformance::{Bench, Case};
use dad_venue::{
    check, Address, Candidate, Decline, Image, LegReq, Mode, Pool, Refusal, Role, Venue, Walk,
};
use dad_venue_openbook_v2::accounts::{events, Market, Orders, MAX_EVENTS};
use dad_venue_openbook_v2::price::{self, Stop, Take, Terms};
use dad_venue_openbook_v2::program::PROGRAM;
use dad_venue_openbook_v2::MODULE;

const CASES: &str = "openbook-v2-";
const DEEP: &str = "openbook-v2-deep";

const MARKET_HAS_EXPIRED: u32 = 6_030;
const INVALID_OPEN_ORDERS_ADMIN: u32 = 6_017;

/// Where the instruction's price, base lots and quote lots sit.
const PRICE_AT: usize = 9;
const LOTS_AT: usize = 17;
const QUOTE_LOTS_AT: usize = 25;

/// The amounts a market is asked for, each way, in atoms.
const LADDER: [u64; 9] = [
    1,
    1_000,
    100_000,
    1_000_000,
    10_000_000,
    100_000_000,
    1_000_000_000,
    20_000_000_000,
    1_000_000_000_000,
];

fn market_key(case: &Case) -> Address {
    let info = MODULE.info();
    let mut found = case
        .accounts
        .iter()
        .filter(|(_, a)| info.role(&a.owner, &a.data) == Some(Role::Pool))
        .map(|(key, _)| *key);
    let key = found.next().expect("a case with no market");
    assert_eq!(found.next(), None, "a case with two markets");
    key
}

fn open(bench: &Bench, key: Address) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(key), &bench.chain())
        .unwrap_or_else(|refusal| panic!("{key}: {refusal}"))
}

fn market(bench: &Bench, key: &Address) -> Market {
    Market::decode(&bench.account(key).unwrap().data).unwrap()
}

fn terms(market: &Market) -> Terms {
    Terms::of(
        market.base_lot,
        market.quote_lot,
        market.maker_fee,
        market.taker_fee,
    )
    .unwrap()
}

/// What `amount` fills on the bench as it is, by the module's own walk.
fn take(bench: &Bench, market: &Market, selling: bool, amount: u64) -> Result<Take, Stop> {
    let terms = terms(market);
    let side = if selling { market.bids } else { market.asks };
    let data = bench.account(&side).unwrap().data;
    let orders = Orders::of(&data, selling, bench.clock().unix_timestamp).unwrap();
    if selling {
        price::sell(&terms, orders, terms.base_lots(amount).unwrap())
    } else {
        price::buy(&terms, orders, terms.quote_lots(amount).unwrap())
    }
}

fn waiting(bench: &Bench, market: &Market) -> u16 {
    events(&bench.account(&market.event_heap).unwrap().data).unwrap()
}

/// `data` of the account at `key`, changed by `write`.
fn written(bench: &mut Bench, key: Address, write: impl FnOnce(&mut Vec<u8>)) {
    let mut account = bench.account(&key).unwrap();
    write(&mut account.data);
    bench.svm.set_account(key, account).unwrap();
}

fn refused_with(why: &str, code: u32) -> bool {
    why.contains(&format!("Custom({code})")) && why.contains(&format!("Program {PROGRAM} failed"))
}

/// **A swap at its quote, held**: the lots filled leave and the quote
/// arrives, to the atom. A sale asked for a price past the last it fills
/// at, or a buy given a lot of the quote less than it spends, runs too, and
/// pays less. The units burnt, with the fills and the events.
fn held(what: &str, case: &Case, bench: &mut Bench, selling: bool, amount: u64) -> (u64, Take) {
    let key = market_key(case);
    let pool = open(bench, key);
    let pair = pool.pair();
    let input = if selling {
        pair.base.mint
    } else {
        pair.quote.mint
    };
    let book = market(bench, &key);
    let filled = take(bench, &book, selling, amount).unwrap();
    let quoted = quote(bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(quoted.walk_steps, Some(filled.fills as u16), "{what}");
    assert_eq!(quoted.fee_amount, filled.rebate, "{what}");
    let gives = if selling {
        filled.base_lots as u64 * book.base_lot as u64
    } else {
        filled.quote_atoms + filled.rebate
    };
    assert!(gives <= amount, "{what}");
    let req = request(bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);

    let mut past = pool.leg(&req, &bench.chain(), &bench.clock()).unwrap();
    let (at, number) = if selling {
        (PRICE_AT, filled.worst + 1)
    } else {
        let spent = filled.quote_atoms / book.quote_lot as u64;
        (QUOTE_LOTS_AT, spent as i64 - 1)
    };
    past.swap.data[at..at + 8].copy_from_slice(&number.to_le_bytes());
    let mut other = bench.clone();
    let trader = other.trader;
    let side = pair.side(&input).unwrap();
    other
        .fund(&trader, &side.mint, &side.token_program, amount)
        .unwrap();
    // The program refuses neither: it fills what it can and succeeds.
    let ran = other
        .run(&past)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    let received = ran.token_delta(&past.destination);
    assert!(received < i128::from(quoted.amount), "{what}: {received}");

    let before = waiting(bench, &book);
    let ran = swap(bench, &*pool, &req)
        .unwrap_or_else(|decline| panic!("{what}: {decline}"))
        .ran()
        .unwrap_or_else(|why| panic!("{what}: quoted {}: {why}", quoted.amount));
    holds(bench, case, &*pool, &req, &ran, (gives, quoted.amount))
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(
        (
            -ran.outcome.token_delta(&ran.leg.source),
            ran.outcome.token_delta(&ran.leg.destination)
        ),
        (i128::from(gives), i128::from(quoted.amount)),
        "{what}: paid and received"
    );
    assert_eq!(
        u32::from(waiting(bench, &book) - before),
        filled.events,
        "{what}: events"
    );
    (ran.leg_units(), filled)
}

#[test]
fn a_case_accounts_for_every_account_a_swap_reads() {
    for (name, case, fresh) in recorded(CASES) {
        let pool = open(&fresh, market_key(&case));
        trades_by_its_bytes(&MODULE, &fresh, &*pool, true, &name).unwrap();
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let reads = pool.reads(&input, Walk::WIDEST, &fresh.chain());
            assert_eq!(reads.len(), 2, "{name}");
            assert_eq!(unaccounted(&case, &fresh, reads), [], "{name}: read");
            for who in 0..WALLETS {
                let bench = fresh.as_wallet(who);
                let req = request(&bench, &*pool, &input, 10_000_000, 1, Mode::ExactIn);
                match pool.leg(&req, &bench.chain(), &bench.clock()) {
                    Ok(leg) => assert_eq!(
                        unaccounted(&case, &bench, names(&leg)),
                        [],
                        "{name}: wallet {who}: named"
                    ),
                    Err(Decline::Layout(_)) => {}
                    Err(other) => panic!("{name}: {other}"),
                }
            }
        }
    }
}

/// **A take pays what the module quoted, to the atom**, each way at every
/// size; and where the module has no number for the depth, a take of that
/// many lots sells a part and succeeds.
#[test]
fn a_take_pays_what_the_module_quoted_to_the_atom() {
    let (mut ran, mut several_orders, mut in_part) = (0, 0, 0);
    for (name, case, fresh) in recorded(CASES) {
        let key = market_key(&case);
        let pool = open(&fresh, key);
        let pair = pool.pair();
        let book = market(&fresh, &key);
        for selling in [false, true] {
            let input = if selling {
                pair.base.mint
            } else {
                pair.quote.mint
            };
            for amount in LADDER {
                let what = format!("{name}: {amount} in, selling {selling}");
                match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                    Ok(quoted) => {
                        let (units, filled) =
                            held(&what, &case, &mut fresh.clone(), selling, amount);
                        println!(
                            "ROW {what}: {} out, {} fills, {} events, {units} units",
                            quoted.amount, filled.fills, filled.events
                        );
                        ran += 1;
                        several_orders += u32::from(filled.fills > 1);
                    }
                    Err(Refusal::NoDepth) => {
                        assert!(take(&fresh, &book, selling, amount).is_err(), "{what}");
                        in_part += u32::from(sold_in_part(&fresh, &*pool, &book, selling, amount));
                    }
                    Err(other) => panic!("{what}: {other}"),
                }
            }
        }
    }
    println!("{ran} ran, {several_orders} of several orders, {in_part} sold in part");
    assert_eq!((ran, several_orders, in_part), (52, 25, 4));
}

/// A sale of more lots than the bids hold, written by hand over a leg of
/// one lot: the program sells what the bids take and succeeds. `false`
/// where there is no such sale to write: a buy, an amount below a lot, a side with no order.
fn sold_in_part(fresh: &Bench, pool: &dyn Pool, book: &Market, selling: bool, amount: u64) -> bool {
    let lots = amount / book.base_lot as u64;
    let one = book.base_lot as u64;
    if !selling || lots == 0 || take(fresh, book, true, one).is_err() {
        return false;
    }
    let input = pool.pair().base.mint;
    let req = request(fresh, pool, &input, one, 0, Mode::ExactIn);
    let mut leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
    leg.swap.data[LOTS_AT..LOTS_AT + 8].copy_from_slice(&lots.to_le_bytes());
    let mut bench = fresh.clone();
    let trader = bench.trader;
    let side = pool.pair().base;
    bench
        .fund(&trader, &side.mint, &side.token_program, amount)
        .unwrap();
    let ran = bench.run(&leg).unwrap_or_else(|why| panic!("{why}"));
    let sold = -ran.token_delta(&leg.source);
    assert!(0 < sold && sold < i128::from(amount), "sold {sold}");
    true
}

/// The orders of a side, best first, as the places of their nodes.
fn places(data: &[u8], bids: bool) -> Vec<usize> {
    let word = |at: usize| u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
    let mut left = if word(12) == 0 { vec![] } else { vec![word(8)] };
    let mut found = Vec::new();
    while let Some(node) = left.pop() {
        let at = 840 + 88 * node;
        if data[at] == 1 {
            let first = usize::from(bids);
            left.push(word(at + 24 + 4 * (1 - first)));
            left.push(word(at + 24 + 4 * first));
        } else {
            found.push(at);
        }
    }
    found
}

/// **Expired orders on the way**: written on the best of each side, they
/// are filled by neither, and the first five leave an event each.
#[test]
fn expired_orders_are_passed_as_the_program_passes_them() {
    let (_, case, fresh) = recorded(DEEP).remove(0);
    let key = market_key(&case);
    let book = market(&fresh, &key);
    for (selling, amount) in [(false, 100_000_000), (true, 1_000_000_000)] {
        for expired in [1usize, 5, 7] {
            let mut bench = fresh.clone();
            let side = if selling { book.bids } else { book.asks };
            written(&mut bench, side, |data| {
                for at in places(data, selling).into_iter().take(expired) {
                    // Placed long ago, for a second.
                    data[at + 2..at + 4].copy_from_slice(&1u16.to_le_bytes());
                }
            });
            let what = format!("{expired} expired, selling {selling}");
            let (units, filled) = held(&what, &case, &mut bench, selling, amount);
            println!(
                "ROW {what}: {} fills, {} events, {units} units",
                filled.fills, filled.events
            );
            assert_eq!(
                filled.events,
                filled.fills + expired.min(5) as u32,
                "{what}"
            );
        }
    }
}

/// **A heap with no room for the take's events** fails it, and is quoted
/// `no_depth`; with room to the last event it runs.
#[test]
fn a_full_heap_is_refused_by_both() {
    let (_, case, fresh) = recorded(DEEP).remove(0);
    let key = market_key(&case);
    let book = market(&fresh, &key);
    let pool = open(&fresh, key);
    let input = pool.pair().quote.mint;
    let amount = 100_000_000;
    let filled = take(&fresh, &book, false, amount).unwrap();
    let req = request(&fresh, &*pool, &input, amount, 1, Mode::ExactIn);
    let leg = pool.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
    for (room, runs) in [(filled.events, true), (filled.events - 1, false)] {
        let mut bench = fresh.clone();
        written(&mut bench, book.event_heap, |data| {
            data[12..14].copy_from_slice(&(MAX_EVENTS - room as u16).to_le_bytes());
        });
        let quoted = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST);
        assert_eq!(quoted.is_ok(), runs, "{quoted:?}");
        let trader = bench.trader;
        let side = pool.pair().quote;
        bench
            .fund(&trader, &side.mint, &side.token_program, amount)
            .unwrap();
        assert_eq!(bench.run(&leg).is_ok(), runs, "room for {room}");
    }
}

/// **What stops a market stops both**: past its last second, and with an
/// admin that signs its orders. A market with an oracle is not priced.
#[test]
fn a_market_that_does_not_trade_is_refused_by_both() {
    let (_, case, fresh) = recorded(DEEP).remove(0);
    let key = market_key(&case);
    let first = open(&fresh, key);
    let input = first.pair().quote.mint;
    let req = request(&fresh, &*first, &input, 10_000_000, 1, Mode::ExactIn);
    let leg = first.leg(&req, &fresh.chain(), &fresh.clock()).unwrap();
    let now = fresh.clock().unix_timestamp;
    let refused = |write: &dyn Fn(&mut Vec<u8>), code: Option<u32>| {
        let mut bench = fresh.clone();
        written(&mut bench, key, write);
        let pool = open(&bench, key);
        let why = quote(
            &bench,
            &*pool,
            &input,
            10_000_000,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .unwrap_err();
        assert!(
            pool.leg(&req, &bench.chain(), &bench.clock()).is_err(),
            "{why}"
        );
        if let Some(code) = code {
            let trader = bench.trader;
            let side = pool.pair().quote;
            bench
                .fund(&trader, &side.mint, &side.token_program, 10_000_000)
                .unwrap();
            let ran = bench.run(&leg).expect_err("the program ran");
            assert!(refused_with(&ran, code), "{ran}");
        }
        why
    };
    let expiry =
        |at: i64| move |data: &mut Vec<u8>| data[48..56].copy_from_slice(&at.to_le_bytes());
    assert!(matches!(
        refused(&expiry(now - 1), Some(MARKET_HAS_EXPIRED)),
        Refusal::Inactive(_)
    ));
    let signer = |data: &mut Vec<u8>| data[88..120].copy_from_slice(&[7; 32]);
    assert!(matches!(
        refused(&signer, Some(INVALID_OPEN_ORDERS_ADMIN)),
        Refusal::Unsupported(_)
    ));
    let oracle = |data: &mut Vec<u8>| data[296..328].copy_from_slice(&[7; 32]);
    assert!(matches!(refused(&oracle, None), Refusal::Unsupported(_)));

    // Its last second trades.
    let mut last = fresh.clone();
    written(&mut last, key, expiry(now));
    held("the last second", &case, &mut last, false, 10_000_000);
}

/// **A buy takes what its input pays for, whatever its slippage**: no floor
/// is in the leg, and the least a route accepts is the `swap` program's.
#[test]
fn a_buy_takes_what_its_input_pays_for_whatever_its_slippage() {
    let (_, case, fresh) = recorded(DEEP).remove(0);
    let key = market_key(&case);
    let pool = open(&fresh, key);
    let input = pool.pair().quote.mint;
    let amount = 100_000_000;
    let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
    for slippage_bps in [0, 100, 10_000] {
        let mut bench = fresh.clone();
        let req = LegReq {
            slippage_bps,
            ..request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn)
        };
        let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(quoted.amount),
            "{slippage_bps}"
        );
        assert!(-ran.outcome.token_delta(&ran.leg.source) <= i128::from(amount));
    }
}

/// **A leg pays the wallet it is asked to pay**, and no output is pinned.
#[test]
fn a_take_pays_another_wallet_and_pins_no_output() {
    let another = wallet(WALLETS - 1);
    let (_, case, fresh) = recorded(DEEP).remove(0);
    let key = market_key(&case);
    let pool = open(&fresh, key);
    let pair = pool.pair();
    for input in [pair.quote.mint, pair.base.mint] {
        let amount = 10_000_000;
        let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
        let mut bench = fresh.clone();
        let req = LegReq {
            recipient: another,
            ..request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn)
        };
        let ran = swap(&mut bench, &*pool, &req).unwrap().ran().unwrap();
        holds(
            &bench,
            &case,
            &*pool,
            &req,
            &ran,
            (
                (-ran.outcome.token_delta(&ran.leg.source)) as u64,
                quoted.amount,
            ),
        )
        .unwrap();
        assert!(matches!(
            quote(&fresh, &*pool, &input, amount, Mode::ExactOut, Walk::WIDEST),
            Err(Refusal::Unsupported(_))
        ));
        let pinned = request(&fresh, &*pool, &input, amount, 1, Mode::ExactOut);
        assert!(matches!(
            pool.leg(&pinned, &fresh.chain(), &fresh.clock()),
            Err(Decline::ExactOutShape(_))
        ));
        check::descriptor(
            &MODULE,
            &*pool,
            &request(&fresh, &*pool, &input, amount, quoted.amount, Mode::ExactIn),
            &another,
            &fresh.chain(),
            &fresh.clock(),
        )
        .unwrap();
    }
}

/// **The build the cases ran is the one the module names**, and the image
/// on chain is as long as it declares.
#[test]
fn the_module_names_the_build_the_cases_ran() {
    let info = MODULE.info();
    for (name, case, _) in recorded(CASES) {
        let ran = &case.programs[&PROGRAM];
        let [proved] = info.proved else {
            panic!("one build proved")
        };
        assert_eq!(
            (proved.sha256, proved.deployed_slot),
            (ran.sha256, ran.deployed_slot),
            "{name}"
        );
        assert_eq!(info.image, Image::Upgradeable(ran.image), "{name}");
    }
}

/// **The two takes a naked leg lets through are built no more.** A sale
/// priced past the book (the program paid 0 against a quote of 990) and a
/// sale larger than the side it takes (it sold a quarter, and succeeded).
/// With no row for the venue the build refuses them; with a row they go
/// through the swap program, which refuses what pays less than the floor.
#[test]
fn a_take_has_no_direct_build() {
    use dad_assembler::Declined;
    use dad_conformance::route::{Ask, Market as BenchMarket};
    use dad_search::route::Step;

    for (name, amount, floor) in [
        (DEEP, 1_000, 990),
        ("openbook-v2-one-sided", 1_000_000_000, 1),
    ] {
        let mut scene = BenchMarket::of(&[name]);
        let none = scene.deploy(&[]);
        let pool = scene.pool(&MODULE);
        let side = pool.pair();
        let step = Step {
            pool: pool.key(),
            input: side.base.mint,
            output: side.quote.mint,
            amount_in: amount,
            amount_out: floor,
            ..Step::default()
        };
        let route = [(&*pool, step)];
        let result = scene.build(
            &none,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &scene.bench.chain(),
        );
        assert_eq!(
            result.map(|b| b.form),
            Err(Declined::VenueNotAllowed(MODULE.info().id)),
            "{name}"
        );

        let deploy = scene.deploy(&[&MODULE]);
        let trader = scene.bench.trader;
        scene
            .bench
            .fund(&trader, &side.base.mint, &side.base.token_program, amount)
            .unwrap();
        // With a row the module itself declines what the book cannot fill;
        // what the book stops filling after the build, the swap program
        // refuses (`a_sale_landed_after_the_bids_went_is_refused_by_swap`).
        let built = scene.build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &scene.bench.chain(),
        );
        assert!(
            matches!(
                built,
                Err(Declined::Leg {
                    route: 0,
                    step: 0,
                    ..
                })
            ),
            "{name}: {:?}",
            built.map(|b| b.form)
        );
    }
}

/// **A sale built on one book and landed on a thinner one is refused.**
/// Another trader's sale lands first and takes bids the quote walked: the
/// naked leg would still succeed at whatever is left, down to a thousandth
/// of the quote, and the swap program refuses the route around it. A first sale that
/// leaves the quote's bids lets the route land.
#[test]
fn a_sale_landed_after_the_bids_went_is_refused_by_swap() {
    use dad_assembler::Form;
    use dad_conformance::route::{land, step, Ask, Market as BenchMarket};
    use dad_wire::SwapError;

    // The first sale, in lots; what the naked leg pays then; what the
    // swap program answers to the route.
    for (front, naked_pays, refused) in [
        (3_400, 95_000, None),
        (3_500, 94_260, Some(SwapError::LegRate(0))),
        (40_000, 100, Some(SwapError::LegRate(0))),
    ] {
        let mut scene = BenchMarket::of(&[DEEP]);
        let deploy = scene.deploy(&[&MODULE]);
        let pool = scene.pool(&MODULE);
        let side = pool.pair();
        let lot = market(&scene.bench, &pool.key()).base_lot as u64;
        let amount = 100 * lot;
        let trader = scene.bench.trader;
        // The trader holds both accounts before the build: the sale that
        // lands first then changes the book and nothing the route reads.
        scene
            .bench
            .fund(&trader, &side.quote.mint, &side.quote.token_program, 0)
            .unwrap();
        scene
            .bench
            .fund(&trader, &side.base.mint, &side.base.token_program, amount)
            .unwrap();
        let quoted = step(&scene.bench, &*pool, side.base.mint, amount, Mode::ExactIn);
        assert_eq!(quoted.amount_out, 95_000);
        let route = [(&*pool, quoted)];
        let built = scene
            .build(
                &deploy,
                &[(&route, 10_000)],
                &Ask::EXACT_IN,
                &scene.bench.chain(),
            )
            .unwrap();
        assert_eq!(built.form, Form::Route);
        let req = request(
            &scene.bench,
            &*pool,
            &side.base.mint,
            amount,
            quoted.amount_out,
            Mode::ExactIn,
        );
        let naked = pool
            .leg(&req, &scene.bench.chain(), &scene.bench.clock())
            .unwrap();

        let first = request(
            &scene.bench,
            &*pool,
            &side.base.mint,
            front * lot,
            0,
            Mode::ExactIn,
        );
        swap(&mut scene.bench, &*pool, &first)
            .unwrap()
            .ran()
            .unwrap();
        // The first sale spent the trader's input: it is given again.
        scene
            .bench
            .fund(&trader, &side.base.mint, &side.base.token_program, amount)
            .unwrap();

        let mut alone = scene.bench.clone();
        let ran = alone.run(&naked).unwrap_or_else(|why| panic!("{why}"));
        assert_eq!(ran.token_delta(&naked.destination), naked_pays, "{front}");
        let landed = land(&scene, &built, &built.instructions);
        match refused {
            None => assert!(landed.is_ok(), "{front}: {:?}", landed.err()),
            Some(error) => {
                let why = landed.err().unwrap_or_else(|| panic!("{front} landed"));
                assert!(
                    why.contains(&format!("Custom({})", error.code())),
                    "{front}: {why}"
                );
            }
        }
    }
}

/// A sale of a whole lot on the deployed order book, assembled and paid
/// through the deployed swap program. The input patch divides atoms by
/// the market's lot size; the outer program holds the output.
#[test]
fn a_whole_lot_pays_its_quote_through_swap() {
    use dad_assembler::Form;
    use dad_conformance::route::{land, step, Ask, Market as BenchMarket};

    let mut scene = BenchMarket::of(&[DEEP]);
    let deploy = scene.deploy(&[&MODULE]);
    let pool = scene.pool(&MODULE);
    let book = market(&scene.bench, &pool.key());
    let side = pool.pair();
    let amount = book.base_lot as u64;
    let trader = scene.bench.trader;
    scene
        .bench
        .fund(&trader, &side.base.mint, &side.base.token_program, amount)
        .unwrap();
    let quoted = step(&scene.bench, &*pool, side.base.mint, amount, Mode::ExactIn);
    let route = [(&*pool, quoted)];
    let built = scene
        .build(
            &deploy,
            &[(&route, 10_000)],
            &Ask::EXACT_IN,
            &scene.bench.chain(),
        )
        .unwrap();
    assert_eq!(built.form, Form::Route);
    let landed = land(&scene, &built, &built.instructions).unwrap();
    let destination =
        dad_token::pda::ata(&trader, &side.quote.token_program, &side.quote.mint).unwrap();
    assert_eq!(
        landed.outcome.token_delta(&destination),
        i128::from(quoted.amount_out)
    );
}

/// **Two hops through the deployed swap program, a book first and second.**
/// WIF sold on the deep book, its USDC into SOL on a recorded CPMM pool; and
/// back, the book's input what the first hop delivered, divided into lots by
/// the swap program. What reaches the trader is the quote of the last hop,
/// to the atom; what is under a lot stays with them, in the first account
/// or in the middle one, which is then not closed.
#[test]
fn a_route_through_the_book_pays_its_quote() {
    use dad_assembler::Form;
    use dad_conformance::route::{chain, land, Ask, Market as BenchMarket};
    use dad_token::pda::ata;

    let cpmm = &dad_venue_raydium_cpmm::MODULE;
    for (first, amount) in [
        (true, 1_234_560_000),
        (true, 1_234_567_891),
        (false, 100_000_000),
    ] {
        let mut scene = BenchMarket::of(&[DEEP, "raydium-cpmm-sol-usdc"]);
        let deploy = scene.deploy(&[cpmm, &MODULE]);
        let pool = scene.pool(cpmm);
        let book = scene.pool(&MODULE);
        let pools = if first {
            [&*book, &*pool]
        } else {
            [&*pool, &*book]
        };
        let usdc = book.pair().quote;
        let input = pools[0].pair().other(&usdc.mint).unwrap();
        let output = pools[1].pair().other(&usdc.mint).unwrap();
        let trader = scene.bench.trader;
        scene
            .bench
            .fund(&trader, &input.mint, &input.token_program, amount)
            .unwrap();
        let steps = chain(&scene.bench, &pools, input.mint, amount);
        let route = [(pools[0], steps[0]), (pools[1], steps[1])];
        let built = scene
            .build(
                &deploy,
                &[(&route, 10_000)],
                &Ask::EXACT_IN,
                &scene.bench.chain(),
            )
            .unwrap();
        assert_eq!(built.form, Form::Route);
        // What the book takes of what it is given: whole lots, or the
        // price of them.
        let given = if first { amount } else { steps[0].amount_out };
        let filled = take(
            &scene.bench,
            &market(&scene.bench, &book.key()),
            first,
            given,
        )
        .unwrap();
        let landed = land(&scene, &built, &built.instructions).unwrap();
        let moved = |side: &dad_venue::Side| {
            let account = ata(&trader, &side.token_program, &side.mint).unwrap();
            landed.outcome.token_delta(&account)
        };
        let out = i128::from(steps[1].amount_out);
        if first {
            let lot = market(&scene.bench, &book.key()).base_lot as u64;
            let sold = filled.base_lots as u64 * lot;
            assert_eq!(sold, amount / lot * lot);
            assert_eq!((moved(&input), moved(&usdc)), (-i128::from(sold), 0));
            // Paid in SOL, unwrapped, to a trader who paid the signature.
            assert_eq!(landed.outcome.lamport_delta(&trader), out - 5_000);
        } else {
            let left = given - filled.quote_atoms - filled.rebate;
            assert!(left > 0, "nothing under the price of a lot to keep");
            assert_eq!(
                (moved(&input), moved(&usdc), moved(&output)),
                (-i128::from(amount), i128::from(left), out)
            );
        }
    }
}
