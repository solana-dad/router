//! **The builder's whole transaction on a node** (`simulateTransaction`,
//! nothing sent).
//!
//! ```text
//! DAD_CONFORMANCE_RPC=<a node's URL> cargo run --bin simulate -- [--frames <file>] <wallet> <atoms>:<pool>[,<pool>...][|<pool>[,<pool>...]...][:<input mint>] ...
//! DAD_CONFORMANCE_RPC=- cargo run --bin simulate -- --pools <case>...
//! ```
//!
//! Each route is fed that many atoms of its input (native SOL unless a
//! mint is given; SOL is wrapped first and unwrapped last) and goes
//! through its pools in order, a pool named by its account or a curve by
//! its coin's mint; routes apart by `|` are a split of the atoms, evenly;
//! the wallet pays and trades, and must hold the input
//! (the node checks no signature). With `DAD_JIT=1` the routes are folded
//! into one `JIT` group (`dad_assembler::jit::fold`, every route one pool
//! on the same two legs; `DAD_JIT_LEGS` the most candidates that take a
//! share, all of them by default) and the program's lines are printed. `--pools` lists the pools of recorded
//! cases. See `dad_conformance::simulate`.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use dad_conformance::rpc::Rpc;
use dad_conformance::simulate::{run, FramePools, Scenario, Simulated};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::Address;

fn said(s: &Simulated) -> String {
    match &s.err {
        None => format!(
            "ok at slot {}, {:?} units, {:?} bytes loaded",
            s.slot, s.units, s.loaded
        ),
        Some(err) => {
            let tail: Vec<&str> = s.logs.iter().rev().take(3).map(String::as_str).collect();
            format!(
                "refused {err} at slot {}, {:?} units; last logs {tail:?}",
                s.slot, s.units
            )
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Ok(url) = std::env::var("DAD_CONFORMANCE_RPC") else {
        eprintln!("DAD_CONFORMANCE_RPC is the node's URL");
        return ExitCode::FAILURE;
    };
    if let [pools, names @ ..] = args.as_slice() {
        if pools == "--pools" {
            for name in names {
                let case = dad_conformance::case::Case::load(
                    &dad_conformance::proof::cases_dir().join(name),
                );
                match case {
                    Ok(case) => {
                        for (key, venue) in dad_conformance::simulate::pools_of(&case) {
                            println!("{name} {venue} {key}");
                        }
                    }
                    Err(why) => println!("{name}: {why}"),
                }
            }
            return ExitCode::SUCCESS;
        }
    }
    let (frames, args) = if let [flag, file, rest @ ..] = args.as_slice() {
        if flag == "--frames" {
            match std::fs::read_to_string(file)
                .map_err(|why| why.to_string())
                .and_then(|text| FramePools::from_json(&text))
            {
                Ok(frames) => (frames, rest),
                Err(why) => {
                    eprintln!("{file}: {why}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            (FramePools::default(), args.as_slice())
        }
    } else {
        (FramePools::default(), args.as_slice())
    };
    let [wallet, first, rest @ ..] = args else {
        eprintln!("usage: simulate [--frames <file>] <wallet> <atoms>:<pool>[,<pool>...][|<pool>[,<pool>...]...][:<input mint>] ...");
        return ExitCode::FAILURE;
    };
    let Ok(wallet) = wallet.parse::<Address>() else {
        eprintln!("{wallet}: not an address");
        return ExitCode::FAILURE;
    };
    let rpc = Rpc::new(url);
    let mut failed = false;
    for text in std::iter::once(first).chain(rest) {
        let mut parts = text.split(':');
        let parsed = (|| {
            let amount = parts.next()?.parse().ok()?;
            let mut routes = parts
                .next()?
                .split('|')
                .map(|route| {
                    route
                        .split(',')
                        .map(|p| p.parse().ok())
                        .collect::<Option<Vec<Address>>>()
                })
                .collect::<Option<Vec<_>>>()?;
            let pools = routes.remove(0);
            Some(Scenario {
                amount,
                pools,
                input: match parts.next() {
                    Some(mint) => mint.parse().ok()?,
                    None => WRAPPED_SOL_MINT,
                },
                also: routes,
                shares: Vec::new(),
            })
        })();
        let Some(scenario) = parsed else {
            eprintln!(
                "{text}: not <atoms>:<pool>[,<pool>...][|<pool>[,<pool>...]...][:<input mint>]"
            );
            failed = true;
            continue;
        };
        match run(&rpc, &wallet, &scenario, &frames) {
            Ok(r) => {
                let others = r.signers.len() - 1;
                println!(
                    "{text}\n  {} via {:?}, slot {}, {} bytes, declared {} units and {} bytes loaded, quoted {}\n  signers: the wallet{}\n  as built: {}",
                    r.venues.join(" > "),
                    r.form,
                    r.slot,
                    r.bytes,
                    r.declared_units,
                    r.declared_loaded,
                    r.amount_out,
                    if others == 0 {
                        " alone".to_string()
                    } else {
                        format!(" and {others} more: {:?} (no wallet can send it)", &r.signers[1..])
                    },
                    said(&r.as_built)
                );
                for (key, pos) in &r.frames {
                    println!(
                        "  {key} opened from frame [{}, {}, {}]",
                        pos.0, pos.1, pos.2
                    );
                }
                if let (Some(tight), Some(short)) = (&r.tight, &r.short) {
                    println!(
                        "  at the node's count: {}\n  one byte under: {}",
                        said(tight),
                        said(short)
                    );
                }
                failed |= others > 0
                    || r.as_built.err.is_some()
                    || !r
                        .as_built
                        .units
                        .is_some_and(|n| n <= u64::from(r.declared_units))
                    || !r
                        .as_built
                        .loaded
                        .is_some_and(|n| n <= u64::from(r.declared_loaded))
                    || !r
                        .tight
                        .as_ref()
                        .is_some_and(|s| s.err.is_none() && s.loaded == r.as_built.loaded)
                    || r.short
                        .as_ref()
                        .and_then(|s| s.err.as_ref())
                        .and_then(|e| e.as_str())
                        != Some("MaxLoadedAccountsDataSizeExceeded");
            }
            Err(why) => {
                println!("{text}\n  not built: {why}");
                failed = true;
            }
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
