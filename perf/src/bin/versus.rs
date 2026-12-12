//! **Our quote against a reference's**, by hand: see [`dad_perf::versus`].
//!
//! ```text
//! cargo run --release --bin versus -- --router main=http://127.0.0.1:4700
//! ```
//!
//! Options: `--router NAME=URL` (one or more; a URL alone is named
//! `ours`), `--reference URL` (Jupiter's public quote API where not
//! named; `none` asks no reference and compares the routers with the
//! first), `--pairs A/B,...` (symbols of [`dad_perf::versus::COINS`] or
//! mints), `--sizes 0.01,1,...` (whole coins of the input; a mint not
//! among the coins is asked in atoms), `--query k=v&...` (added to every
//! router's query), `--pause-ms N` (between two reference asks, 1,100 by
//! default: the public API answers about one a second), `--json` (one
//! line a row). Exit status: 0 done, 2 an option that does not read.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::process::{Command, ExitCode};
use std::thread::sleep;
use std::time::Duration;

use dad_perf::versus::{
    atoms, coin, diff_bps, median, query, read, Quoted, PAIRS, REFERENCE, SIZES,
};
use serde_json::{json, Value};

/// `GET url` through `curl`: the answer read as JSON, or why not.
fn get(url: &str) -> Result<Value, String> {
    let out = Command::new("curl")
        .args(["-sS", "--max-time", "20", url])
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("not JSON: {e}"))
}

fn ask(base: &str, q: &str) -> Result<Quoted, String> {
    let answer = get(&format!("{}/quote?{q}", base.trim_end_matches('/')))?;
    read(&answer).ok_or_else(|| {
        let mut text = answer.to_string();
        text.truncate(160);
        text
    })
}

struct Options {
    routers: Vec<(String, String)>,
    reference: Option<String>,
    pairs: String,
    sizes: String,
    extra: String,
    pause: Duration,
    json: bool,
}

fn options() -> Result<Options, String> {
    let mut o = Options {
        routers: Vec::new(),
        reference: Some(REFERENCE.to_string()),
        pairs: PAIRS.to_string(),
        sizes: SIZES.to_string(),
        extra: String::new(),
        pause: Duration::from_millis(1_100),
        json: false,
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} takes a value"));
        match arg.as_str() {
            "--router" => {
                let v = value()?;
                let (name, url) = v.split_once('=').unwrap_or(("ours", &v));
                o.routers.push((name.to_string(), url.to_string()));
            }
            "--reference" => {
                let v = value()?;
                o.reference = (v != "none").then_some(v);
            }
            "--pairs" => o.pairs = value()?,
            "--sizes" => o.sizes = value()?,
            "--query" => o.extra = value()?,
            "--pause-ms" => {
                o.pause = Duration::from_millis(value()?.parse().map_err(|_| "--pause-ms")?)
            }
            "--json" => o.json = true,
            other => return Err(format!("unknown option {other}")),
        }
    }
    if o.routers.is_empty() {
        return Err("name a router: --router NAME=URL".to_string());
    }
    Ok(o)
}

fn main() -> ExitCode {
    let o = match options() {
        Ok(o) => o,
        Err(why) => {
            eprintln!("versus: {why}");
            return ExitCode::from(2);
        }
    };
    // The median difference of each router, by size.
    let mut diffs: BTreeMap<(String, String), Vec<f64>> = BTreeMap::new();
    for pair in o.pairs.split(',') {
        let Some((a, b)) = pair.split_once('/') else {
            eprintln!("versus: {pair} is no pair");
            return ExitCode::from(2);
        };
        let (Some((input, decimals)), Some((output, _))) = (coin(a), coin(b)) else {
            eprintln!("versus: {pair}: a coin it does not know");
            return ExitCode::from(2);
        };
        for size in o.sizes.split(',') {
            let Some(amount) = atoms(size, decimals) else {
                eprintln!("versus: {size} {a} does not read");
                return ExitCode::from(2);
            };
            let ours: Vec<(String, Result<Quoted, String>)> = o
                .routers
                .iter()
                .map(|(name, url)| {
                    (
                        name.clone(),
                        ask(url, &query(&input, &output, amount, &o.extra)),
                    )
                })
                .collect();
            let reference = match &o.reference {
                Some(url) => {
                    let quoted = ask(url, &query(&input, &output, amount, ""));
                    sleep(o.pause);
                    Some(quoted)
                }
                None => None,
            };
            // What each router is compared with: the reference, else the
            // first router.
            let against = match &reference {
                Some(Ok(r)) => Some(r.out),
                Some(Err(_)) => None,
                None => ours
                    .first()
                    .and_then(|(_, q)| q.as_ref().ok())
                    .map(|q| q.out),
            };
            let mut row = json!({"pair": pair, "size": size, "amount": amount});
            let mut line = format!("{pair:<12} {size:>8}");
            if let Some(r) = &reference {
                match r {
                    Ok(r) => {
                        row["reference"] = json!({"out": r.out, "routes": r.routes});
                        line.push_str(&format!("  ref {:>16} [{}]", r.out, r.routes.join(", ")));
                    }
                    Err(why) => {
                        row["reference"] = json!({"error": why});
                        line.push_str(&format!("  ref error {why}"));
                    }
                }
            }
            for (name, q) in &ours {
                match q {
                    Ok(q) => {
                        let d = against.map(|r| diff_bps(q.out, r));
                        if let Some(d) = d {
                            diffs
                                .entry((name.clone(), size.to_string()))
                                .or_default()
                                .push(d);
                        }
                        row[name] = json!({"out": q.out, "routes": q.routes, "diff_bps": d});
                        line.push_str(&format!(
                            "  {name} {:>16} {:>+8.2} bp [{}]",
                            q.out,
                            d.unwrap_or(0.0),
                            q.routes.join(", ")
                        ));
                    }
                    Err(why) => {
                        row[name] = json!({"error": why});
                        line.push_str(&format!("  {name} error {why}"));
                    }
                }
            }
            if o.json {
                println!("{row}");
            } else {
                println!("{line}");
            }
        }
    }
    println!("median difference in bps, by router and size (positive: more than the reference):");
    for ((name, size), mut values) in diffs {
        let n = values.len();
        let m = median(&mut values).unwrap_or(0.0);
        println!("  {name:<10} {size:>8}  {m:>+8.2}  ({n} pairs)");
    }
    ExitCode::SUCCESS
}
