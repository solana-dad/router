//! **A build takes the blockhash and the chain's price from memory**: a
//! build with `userAccounts` and its bytes makes no call to the node; a
//! delegated priority fee is the chain's price as last read, held to the
//! floor and the ceiling, and a number the request writes wins over it;
//! with no blockhash held, a route that builds is answered 503
//! `blockhash_unavailable`.

mod world;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use dad_api::priority::Source;
use dad_api::Code;
use dad_router::build::PRICE_PROBE;
use dad_testkit::vaults::VaultsSpec;
use serde_json::json;
use world::*;

/// The coin of these tests, against SOL in its canonical pool.
fn coin_pool(name: &str) -> VaultsSpec {
    VaultsSpec::canonical(coin(name), [1_000 * E9, 1_000 * E9])
}

/// The wallet's associated account of `mint`.
fn ata(mint: &dad_venue::Address) -> dad_venue::Address {
    dad_token::pda::ata(&WALLET, &dad_token::address::TOKEN_PROGRAM, mint).unwrap()
}

/// A pair build of SOL for the coin `one`, with `more` fields.
fn build_of(more: serde_json::Value) -> serde_json::Value {
    let mut body = json!({
        "userPublicKey": WALLET.to_string(),
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
        "asLegacyTransaction": false,
    });
    for (key, value) in more.as_object().expect("fields") {
        body[key] = value.clone();
    }
    body
}

/// **The pair quoted once**, as a client does before it builds: the
/// first request for a coin fetches the pools derived from it that the
/// router never saw, on its own path, by design; the next ones do not.
fn quoted(w: &World) {
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("one").to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("served");
    // What the quote reads behind it lands first: a build of the coin
    // waits for it.
    assert!(w.settled(&asked), "the coin's reads landed");
}

/// **A moment the router's own reads leave alone**: just after the node
/// was asked for a blockhash (the next in 2 s), then for the `Clock` the
/// chain task reads once a second while the feed is quiet (the next in
/// 1 s), the fees asked less than 15 s ago (the next in 5 s at least).
fn quiet(w: &World) {
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        assert!(Instant::now() < deadline, "no quiet moment");
        let fees = w.node.last("priority_fees");
        if fees.is_none_or(|at| at.elapsed() >= Duration::from_secs(15)) {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        let hashes = w.node.hashes.load(Ordering::Relaxed);
        assert!(w.until(|w| w.node.hashes.load(Ordering::Relaxed) > hashes));
        let read = w.node.last("accounts");
        assert!(w.until(|w| w.node.last("accounts") != read));
        if w.node
            .last("priority_fees")
            .is_some_and(|at| at.elapsed() < Duration::from_secs(15))
        {
            return;
        }
    }
}

/// The calls made on this thread since `before` of them.
fn since(w: &World, before: usize) -> Vec<&'static str> {
    w.node.calls_here()[before..].to_vec()
}

/// Both of the wallet's accounts said.
fn said() -> serde_json::Value {
    json!({
        ata(&SOL).to_string(): "exists",
        ata(&coin("one")).to_string(): "absent",
    })
}

/// **A build with `userAccounts` and its bytes makes no call to the
/// node**: no blockhash, no recent fees, no account, on the build's
/// thread or any other while it runs (at a moment the router's own reads
/// leave alone); its bytes are on the blockhash the router holds, its last valid
/// height the hash's, its delegated fee the chain's price held.
#[test]
fn a_build_with_user_accounts_and_its_bytes_makes_no_node_call() {
    let w = world_chain(
        kit(),
        vec![coin_pool("one")],
        Some(NODE_HASH),
        Some(vec![40_000; 150]),
    );
    assert!(
        w.until(|w| w.router.blockhash().is_some()),
        "no blockhash held"
    );
    assert!(
        w.until(|w| w.router.chain_price().source == Source::Chain),
        "no price read"
    );
    quoted(&w);
    let ask = w
        .build_ask(build_of(json!({
            "userAccounts": said(),
            "serialize": true,
            "prioritizationFeeLamports": "auto",
        })))
        .expect("reads");
    quiet(&w);
    let (before, anywhere) = (w.node.calls_here().len(), w.node.calls_anywhere());
    let building = block_on(w.router.build(&ask)).expect("built");
    assert_eq!(
        since(&w, before),
        Vec::<&str>::new(),
        "a call to the node on the build's path"
    );
    assert_eq!(
        w.node.calls_anywhere(),
        anywhere,
        "a call to the node, on any thread, during the build"
    );
    assert_eq!(building.reads, 0);
    let tx = building.built.transaction.as_ref().expect("its bytes");
    assert!(tx.windows(32).any(|w| w == HASH), "on the hash held");
    assert_eq!(building.stamp.last_valid_block_height, Some(1_000));
    assert_eq!(building.built.priority_micro_lamports, 40_000);
    assert_eq!(building.stamp.priority_source, Source::Chain);
    w.router.stop();
}

/// **The chain's price, the ceiling, and the request's number**: the fees
/// are asked on the router's three accounts; a delegated fee is the 75th
/// percentile of the window read, said `chain`;
/// over the ceiling it is the ceiling, said `ceiling`; a price a unit the
/// request writes wins, said `client`; a zero written stays zero, with no
/// priority fee, said `none`.
#[test]
fn a_delegated_fee_is_the_chains_price_and_a_number_written_wins() {
    let mut window = vec![0u64; 50];
    window.extend([30_000; 50]);
    window.extend([60_000; 50]);
    let w = world_chain(kit(), vec![coin_pool("one")], Some(NODE_HASH), Some(window));
    assert!(w.until(|w| w.router.chain_price().source == Source::Chain));
    let built = |more: serde_json::Value| {
        let ask = w.build_ask(build_of(more)).expect("reads");
        block_on(w.router.build(&ask)).expect("built")
    };
    let asked = w.node.fees_asked.lock().unwrap().clone();
    assert!(!asked.is_empty());
    assert!(
        asked.iter().all(|keys| keys[..] == PRICE_PROBE[..]),
        "the fees asked on {asked:?}"
    );
    let auto = built(json!({"userAccounts": said(), "prioritizationFeeLamports": "auto"}));
    // 150 fees: place ceil(75 × 149 / 100) = 112 of the sorted window.
    assert_eq!(auto.built.priority_micro_lamports, 60_000);
    assert_eq!(auto.stamp.priority_source, Source::Chain);
    let per_unit = built(json!({
        "userAccounts": said(),
        "prioritizationFeeLamports": "auto",
        "computeUnitPriceMicroLamports": 7,
    }));
    assert_eq!(per_unit.built.priority_micro_lamports, 7);
    assert_eq!(per_unit.stamp.priority_source, Source::Client);
    let zero = built(json!({"userAccounts": said(), "prioritizationFeeLamports": 0}));
    assert_eq!(zero.built.priority_micro_lamports, 0);
    assert_eq!(zero.built.priority_lamports, 0);
    assert_eq!(zero.stamp.priority_source, Source::None);
    w.router.stop();

    let w = world_chain(
        kit(),
        vec![coin_pool("one")],
        Some(NODE_HASH),
        Some(vec![5_000_000; 150]),
    );
    assert!(w.until(|w| w.router.chain_price().source == Source::Ceiling));
    let ask = w
        .build_ask(build_of(
            json!({"userAccounts": said(), "prioritizationFeeLamports": "auto"}),
        ))
        .expect("reads");
    let ceiling = block_on(w.router.build(&ask)).expect("built");
    assert_eq!(ceiling.built.priority_micro_lamports, 1_000_000);
    assert_eq!(ceiling.stamp.priority_source, Source::Ceiling);
    w.router.stop();
}

/// **No blockhash held**, from a node that gives none: a build that asks
/// for its bytes is answered 503 `blockhash_unavailable`, today's body,
/// with no call to the node on its path; the same build without its bytes
/// is built.
#[test]
fn with_no_blockhash_held_a_build_of_its_bytes_is_503() {
    let w = world_chain(kit(), vec![coin_pool("one")], None, None);
    assert!(w.until(|w| w.node.hashes.load(Ordering::Relaxed) > 0));
    assert_eq!(w.router.blockhash(), None);
    quoted(&w);
    let ask = w
        .build_ask(build_of(json!({"userAccounts": said(), "serialize": true})))
        .expect("reads");
    let before = w.node.calls_here().len();
    let refused = block_on(w.router.build(&ask)).expect_err("refused");
    assert_eq!(refused.code, Code::BlockhashUnavailable);
    assert_eq!(refused.code.status(), 503);
    assert_eq!(since(&w, before), Vec::<&str>::new());
    let ask = w
        .build_ask(build_of(json!({"userAccounts": said()})))
        .expect("reads");
    let built = block_on(w.router.build(&ask)).expect("built without its bytes");
    assert!(built.built.transaction.is_none());
    w.router.stop();
}
