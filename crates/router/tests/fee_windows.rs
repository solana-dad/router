//! **The chain's price, pinned on recorded windows**: on windows of recent
//! prioritization fees recorded from mainnet (`data/fee-windows.txt`, its
//! page says how), each window's price a compute unit and its word
//! (`chain`, `floor`, `ceiling`) are those the rule gives for the window, and a build that delegates its
//! fee on a node that answers a window is made with that price.

mod world;

use dad_router::build::{price_of_window, PRICE_PROBE};
use dad_testkit::vaults::VaultsSpec;
use serde_json::json;
use world::*;

const WINDOWS: &str = include_str!("data/fee-windows.txt");

/// A recorded window: its first and last slot, the price and the word
/// the rule gives it, its fees by slot.
struct Window {
    first: u64,
    last: u64,
    price: u64,
    word: String,
    fees: Vec<u64>,
}

fn windows() -> Vec<Window> {
    WINDOWS
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .map(|line| {
            let mut words = line.split_whitespace();
            let mut number =
                || -> u64 { words.next().expect("a field").parse().expect("a number") };
            let (first, last, price) = (number(), number(), number());
            let word = words.next().expect("a word").to_string();
            let fees = words.map(|f| f.parse().expect("a fee")).collect();
            Window {
                first,
                last,
                price,
                word,
                fees,
            }
        })
        .collect()
}

/// **Each recorded window is priced by the rule**, to the micro-lamport and
/// the word; the windows are many, each of the chain's full length, and
/// at least one of them is the chain's own price, not a bound.
#[test]
fn each_recorded_window_is_priced_by_the_rule() {
    let windows = windows();
    assert_eq!(windows.len(), 60);
    for w in &windows {
        assert!(
            w.fees.len() == 150,
            "{}..{}: {} fees",
            w.first,
            w.last,
            w.fees.len()
        );
        let price = price_of_window(&w.fees);
        assert_eq!(
            (price.micro_lamports, price.source.label()),
            (w.price, w.word.as_str()),
            "the window {}..{}",
            w.first,
            w.last
        );
    }
    let chain = windows.iter().filter(|w| w.word == "chain").count();
    assert_eq!(chain, 9, "windows priced by the chain");
}

/// **A build on a recorded window**: the node answers each window priced
/// by the chain, and a build that delegates its fee is made with the price
/// the rule gives it, said `chain`.
#[test]
fn a_build_on_a_recorded_window_is_priced_by_the_rule() {
    let windows = windows();
    for w in windows.iter().filter(|w| w.word == "chain").take(3) {
        let one = VaultsSpec::canonical(coin("one"), [1_000 * E9, 1_000 * E9]);
        let world = world_chain(kit(), vec![one], Some(NODE_HASH), Some(w.fees.clone()));
        assert!(world.until(|x| x.router.chain_price().micro_lamports == w.price));
        let ask = world
            .build_ask(json!({
                "userPublicKey": WALLET.to_string(),
                "inputMint": SOL.to_string(),
                "outputMint": coin("one").to_string(),
                "amount": "1000000000",
                "prioritizationFeeLamports": "auto",
            }))
            .expect("reads");
        let building = block_on(world.router.build(&ask)).expect("built");
        assert_eq!(building.built.priority_micro_lamports, w.price);
        assert_eq!(building.stamp.priority_source.label(), w.word);
        world.router.stop();
    }
}

/// The accounts the windows were asked on are the ones the router asks
/// on.
#[test]
fn the_windows_were_asked_on_the_routers_accounts() {
    let header = WINDOWS
        .lines()
        .find_map(|l| l.strip_prefix("# accounts: "))
        .expect("the accounts");
    let asked: Vec<String> = PRICE_PROBE.iter().map(|a| a.to_string()).collect();
    assert_eq!(header.split(' ').collect::<Vec<_>>(), asked);
}
