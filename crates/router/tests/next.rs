//! **The swaps that follow a quote in one bundle** (`next`, [`Router::next`]):
//! each priced on a launch curve as the swaps before it leave it, what the
//! curve's own numbers pay at that place; each written as the
//! `quoteResponse` a build is sent, and built from it with the floor of
//! its own place. A route through a pool whose module does not say the
//! pool a swap leaves is `unsupported`.

mod world;

use dad_api::quote::Stamp;
use dad_api::Code;
use dad_testkit::accounts::Chain;
use dad_testkit::curve::{CurveSpec, CurveState};
use dad_testkit::vaults::VaultsSpec;
use dad_venue::{Direction, Mode};
use serde_json::json;
use world::*;

/// The wallet's associated account of `mint`.
fn ata(mint: &dad_venue::Address) -> dad_venue::Address {
    dad_token::pda::ata(&WALLET, &dad_token::address::TOKEN_PROGRAM, mint).unwrap()
}

#[test]
fn each_swap_of_a_bundle_is_quoted_and_built_at_its_place() {
    let curve = CurveSpec::new(coin("bundle"));
    let modules = kit();
    let w = world_with(modules, Vec::new(), vec![curve], &Chain::new(), settings());
    let amounts = [E9, 2 * E9, E9 / 2];
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("bundle").to_string(),
        "amount": amounts[0].to_string(),
        "slippageBps": 300,
        "next": [amounts[1].to_string(), amounts[2]],
    }));
    assert!(!asked.ask.split, "a bundle's swaps take one route");
    let quoted = block_on(w.router.quote_request(&asked)).expect("answered");
    let found = quoted.answer.as_ref().expect("the curve quoted");
    let next = w
        .router
        .next(found, &quoted.asked, &amounts[1..])
        .expect("the curve says what a swap leaves");

    let mut state = CurveState::LAUNCH;
    let mut paid = Vec::new();
    for amount in amounts {
        let swapped = state.swap(Direction::Buy, amount, Mode::ExactIn).unwrap();
        paid.push(swapped.amount);
        state = swapped.after;
    }
    assert_eq!(found.amount_out, paid[0]);
    let outs: Vec<u64> = next.iter().map(|(answer, _)| answer.amount_out).collect();
    assert_eq!(outs, paid[1..]);

    let venues = w.router.wire_venues();
    let stamp = Stamp {
        quote_id: quoted.quote_id,
        ticket: None,
        time_taken: 0.0,
    };
    for (place, (answer, at)) in next.iter().enumerate() {
        let written = dad_api::quote::answer(answer, at, &venues, &stamp).unwrap();
        assert_eq!(written.in_amount, amounts[place + 1].to_string());
        assert_eq!(written.out_amount, paid[place + 1].to_string());
        let floor =
            dad_tx::quote::threshold(Mode::ExactIn, amounts[place + 1], paid[place + 1], 300);
        assert_eq!(written.other_amount_threshold, floor.to_string());
        let ask = w
            .build_ask(json!({
                "userPublicKey": WALLET.to_string(),
                "quoteResponse": written,
                "userAccounts": {
                    ata(&SOL).to_string(): "exists",
                    ata(&coin("bundle")).to_string(): "absent",
                },
            }))
            .expect("reads");
        let built = block_on(w.router.build(&ask)).expect("built from its quote");
        assert_eq!(
            (
                built.routes.amount_in,
                built.routes.amount_out,
                built.routes.slippage_bps
            ),
            (amounts[place + 1], paid[place + 1], 300),
            "{place}"
        );
    }
    w.router.stop();
}

#[test]
fn a_route_through_a_pool_that_does_not_say_what_a_swap_leaves_is_unsupported() {
    let pool = VaultsSpec::canonical(coin("vaults"), [1_000 * E9, 1_000 * E9]);
    let w = world(kit(), vec![pool], &Chain::new());
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("vaults").to_string(),
        "amount": E9.to_string(),
    }));
    let quoted = block_on(w.router.quote_request(&asked)).expect("answered");
    let found = quoted.answer.as_ref().expect("the pool quoted");
    let refused = w.router.next(found, &quoted.asked, &[E9]).unwrap_err();
    assert_eq!(refused.code, Code::Unsupported);
    assert!(refused.detail.starts_with("next: "), "{}", refused.detail);
    w.router.stop();
}
