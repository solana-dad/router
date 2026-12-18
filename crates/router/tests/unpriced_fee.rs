//! **A fee only the build asks for is answered as the transaction holds
//! it.** A quote sent back that priced no fee, built with `feeAccount`
//! and `feeBps`: the program takes the fee out of the input or the output,
//! and the transaction's bound makes room for it. The answer's
//! `otherAmountThreshold` (what a client shows as the least the wallet
//! receives, exact-in, or the most it gives, exact-out) and its amounts
//! are the transaction's, equal to `minReturn` and `maxAmountIn`.

mod world;

use dad_testkit::accounts::{address, Chain};
use dad_testkit::vaults::VaultsSpec;
use serde_json::json;
use world::*;

fn x() -> dad_venue::Address {
    coin("unpriced fee x")
}

/// Red (the quote's threshold written, which knew no fee): exact-in on the
/// input, `otherAmountThreshold` 991,026,946 against a floor of
/// 981,116,676; exact-out, a bound under the most the transaction may
/// spend.
#[test]
fn a_fee_only_the_build_asks_for_is_answered_as_the_transaction_holds_it() {
    let pool = VaultsSpec::canonical(x(), [1_000 * E9, 1_000 * E9]);
    let w = world(kit(), vec![pool], &Chain::new());
    let fee_wallet = address("integrator");
    for (mode, amount) in [("ExactIn", "1000000000"), ("ExactOut", "500000000")] {
        let asked = w.quote_ask(json!({
            "inputMint": SOL.to_string(),
            "outputMint": x().to_string(),
            "amount": amount,
            "swapMode": mode,
            "slippageBps": 50,
        }));
        block_on(w.router.quote_request(&asked)).expect("served");
        assert!(w.settled(&asked));
        let quoted = block_on(w.router.quote_request(&asked)).expect("served");
        let found = quoted.answer.as_ref().expect("a route");
        let response =
            dad_api::quote::answer(found, &asked, &w.router.wire_venues(), &quoted.stamp())
                .expect("written");
        let sides: &[bool] = if mode == "ExactIn" {
            &[true, false]
        } else {
            &[true]
        };
        for (&on_input, bps) in sides.iter().flat_map(|s| [(s, 100u16), (s, 1_000)]) {
            let ask = w
                .build_ask(json!({
                    "userPublicKey": WALLET.to_string(),
                    "quoteResponse": serde_json::to_value(&response).unwrap(),
                    "feeAccount": fee_wallet.to_string(),
                    "feeBps": bps,
                    "feeOnInput": on_input,
                }))
                .expect("reads");
            let b = block_on(w.router.build(&ask)).expect("built");
            let written = dad_api::build::answer(
                &b.built,
                &ask,
                &b.routes,
                &w.router.wire_venues(),
                &b.stamp,
            )
            .unwrap();
            let what = format!("{mode} {bps} bps on the input {on_input}");
            let threshold: u64 = written.other_amount_threshold.parse().unwrap();
            let bound = if mode == "ExactIn" {
                written.min_return
            } else {
                written.max_amount_in
            };
            assert_eq!(
                threshold, bound,
                "{what}: the threshold is the transaction's"
            );
            assert_eq!(written.in_amount, b.built.amount_in.to_string(), "{what}");
            assert_eq!(written.out_amount, b.built.amount_out.to_string(), "{what}");
        }
        // No fee: the quote's own threshold, as before.
        let ask = w
            .build_ask(json!({
                "userPublicKey": WALLET.to_string(),
                "quoteResponse": serde_json::to_value(&response).unwrap(),
            }))
            .expect("reads");
        let b = block_on(w.router.build(&ask)).expect("built");
        let written =
            dad_api::build::answer(&b.built, &ask, &b.routes, &w.router.wire_venues(), &b.stamp)
                .unwrap();
        assert_eq!(
            written.other_amount_threshold, response.other_amount_threshold,
            "{mode}"
        );
    }
    w.router.stop();
}
