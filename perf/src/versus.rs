//! **Our quote against a reference's**: what a router pays for the same
//! asks as another quoting service, pair by pair and size by size.
//!
//! ```text
//! cargo run --release --bin versus -- --router main=http://127.0.0.1:4700 \
//!     [--router branch=http://127.0.0.1:4701] [--reference <url>] \
//!     [--pairs SOL/USDC,USDC/SOL] [--sizes 0.01,1,100,1000] [--query <extra>]
//! ```
//!
//! For each pair and size (in whole coins of the input) every router is
//! asked `GET <url>/quote?inputMint&outputMint&amount&slippageBps=50`, and
//! the reference the same query at its own URL, one after the other: the
//! chain moves between two answers, so a row is a sample, not a proof.
//! The reference is any service that answers the same shape of quote; by
//! default Jupiter's public quote API ([`REFERENCE`]). Each row says what
//! each paid, the difference in basis points of the reference's output
//! (positive: we pay more), and the routes each served, by label and
//! percent. A summary gives the median difference by size.
//!
//! Requests go through `curl`, as the conformance tools' do: a tool run by
//! hand is not worth an HTTP client among the dependencies. It is never in
//! the gate, which reads no network: only the reading and the arithmetic
//! here are, as tests.

use serde_json::Value;

/// The reference asked where none is named: Jupiter's public quote API.
pub const REFERENCE: &str = "https://lite-api.jup.ag/swap/v1";

/// The coins a pair may name, by symbol: their mints and decimals.
pub const COINS: [(&str, &str, u32); 8] = [
    ("SOL", "So11111111111111111111111111111111111111112", 9),
    ("USDC", "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 6),
    ("USDT", "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB", 6),
    ("JUP", "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN", 6),
    ("JITOSOL", "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn", 9),
    ("MSOL", "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So", 9),
    ("BONK", "DezXAZ8z7PnrnRJjz3wXBoRgixCa6xjnB7YaB1pPB263", 5),
    ("WIF", "EKpQGSJtjMFqKZ9KQanSqYXRcF8fBopzLHYxdM65zcjm", 6),
];

/// The pairs asked where none are named.
pub const PAIRS: &str =
    "SOL/USDC,USDC/SOL,SOL/USDT,USDC/USDT,SOL/JUP,JUP/USDC,SOL/JITOSOL,SOL/BONK";

/// The sizes asked where none are named, in whole coins of the input.
pub const SIZES: &str = "0.01,1,100,1000";

/// A coin: its mint and decimals, by symbol or by mint (decimals then
/// unknown: 0).
pub fn coin(name: &str) -> Option<(String, u32)> {
    let upper = name.to_ascii_uppercase();
    COINS
        .iter()
        .find(|(symbol, _, _)| *symbol == upper)
        .map(|(_, mint, decimals)| ((*mint).to_string(), *decimals))
        .or_else(|| (name.len() >= 32).then(|| (name.to_string(), 0)))
}

/// `amount` whole coins of `decimals` in atoms: a decimal written with a
/// point or none, at most as many places as the coin has.
pub fn atoms(amount: &str, decimals: u32) -> Option<u64> {
    let (whole, part) = amount.split_once('.').unwrap_or((amount, ""));
    if part.len() > decimals as usize || (whole.is_empty() && part.is_empty()) {
        return None;
    }
    let digits = |text: &str| text.is_empty() || text.bytes().all(|b| b.is_ascii_digit());
    if !digits(whole) || !digits(part) {
        return None;
    }
    let scale = 10u64.checked_pow(decimals)?;
    let whole: u64 = if whole.is_empty() {
        0
    } else {
        whole.parse().ok()?
    };
    let mut fraction: u64 = if part.is_empty() {
        0
    } else {
        part.parse().ok()?
    };
    for _ in part.len()..decimals as usize {
        fraction = fraction.checked_mul(10)?;
    }
    whole.checked_mul(scale)?.checked_add(fraction)
}

/// **A quote as the reference and the router both answer it**: what it
/// pays, and its routes as `label percent%` each, in the order listed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quoted {
    pub out: u64,
    pub routes: Vec<String>,
}

/// A quote answer read: `None` where it carries no `outAmount`.
pub fn read(answer: &Value) -> Option<Quoted> {
    let out = answer["outAmount"].as_str()?.parse().ok()?;
    let mut routes = Vec::new();
    for step in answer["routePlan"].as_array().into_iter().flatten() {
        let label = step["swapInfo"]["label"].as_str().unwrap_or("?");
        match step["percent"].as_u64() {
            Some(percent) if percent < 100 => routes.push(format!("{label} {percent}%")),
            _ => routes.push(label.to_string()),
        }
    }
    Some(Quoted { out, routes })
}

/// What `ours` pays over `reference`, in basis points of the reference's
/// output, to a hundredth: positive where we pay more.
pub fn diff_bps(ours: u64, reference: u64) -> f64 {
    if reference == 0 {
        return 0.0;
    }
    let d = (i128::from(ours) - i128::from(reference)) as f64 / reference as f64 * 10_000.0;
    (d * 100.0).round() / 100.0
}

/// The median of `values`, `None` of none.
pub fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let mid = values.len() / 2;
    Some(if values.len().is_multiple_of(2) {
        (values[mid - 1] + values[mid]) / 2.0
    } else {
        values[mid]
    })
}

/// The query of an ask: the mints, the amount in atoms, 50 bps of
/// slippage, and what the caller adds.
pub fn query(input: &str, output: &str, amount: u64, extra: &str) -> String {
    let mut q = format!("inputMint={input}&outputMint={output}&amount={amount}&slippageBps=50");
    if !extra.is_empty() {
        q.push('&');
        q.push_str(extra.trim_start_matches('&'));
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amounts_are_read_in_whole_coins() {
        assert_eq!(atoms("0.01", 9), Some(10_000_000));
        assert_eq!(atoms("1000", 9), Some(1_000_000_000_000));
        assert_eq!(atoms("1.5", 6), Some(1_500_000));
        assert_eq!(atoms(".5", 6), Some(500_000));
        assert_eq!(atoms("1.0000001", 6), None);
        assert_eq!(atoms("1e3", 6), None);
        assert_eq!(atoms("", 6), None);
        assert_eq!(atoms("99999999999", 9), None);
    }

    #[test]
    fn coins_are_named_by_symbol_or_mint() {
        assert_eq!(coin("usdc").map(|c| c.1), Some(6));
        assert_eq!(coin("SOL").unwrap().0, COINS[0].1);
        let mint = "JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN";
        assert_eq!(coin(mint).map(|c| c.0), Some(mint.to_string()));
        assert_eq!(coin("NOPE"), None);
        for pair in PAIRS.split(',') {
            let (a, b) = pair.split_once('/').unwrap();
            assert!(coin(a).is_some() && coin(b).is_some(), "{pair}");
        }
    }

    #[test]
    fn a_quote_reads_its_output_and_routes() {
        let answer: Value = serde_json::from_str(
            r#"{"outAmount":"6270948544","routePlan":[
                {"swapInfo":{"label":"A"},"percent":88},
                {"swapInfo":{"label":"B"},"percent":12},
                {"swapInfo":{"label":"C"},"percent":100}]}"#,
        )
        .unwrap();
        let quoted = read(&answer).unwrap();
        assert_eq!(quoted.out, 6_270_948_544);
        assert_eq!(quoted.routes, ["A 88%", "B 12%", "C"]);
        assert_eq!(read(&serde_json::json!({"error": "no route"})), None);
    }

    #[test]
    fn the_difference_is_in_bps_of_the_reference() {
        assert_eq!(diff_bps(62_632_533_254, 62_701_468_920), -10.99);
        assert_eq!(diff_bps(10_001, 10_000), 1.0);
        assert_eq!(diff_bps(1, 0), 0.0);
        assert_eq!(median(&mut [3.0, -1.0, 2.0]), Some(2.0));
        assert_eq!(median(&mut [4.0, 1.0]), Some(2.5));
        assert_eq!(median(&mut []), None);
    }

    #[test]
    fn a_query_names_the_ask() {
        assert_eq!(
            query("A", "B", 5, "&allowSplit=false"),
            "inputMint=A&outputMint=B&amount=5&slippageBps=50&allowSplit=false"
        );
        assert_eq!(
            query("A", "B", 5, ""),
            "inputMint=A&outputMint=B&amount=5&slippageBps=50"
        );
    }
}
