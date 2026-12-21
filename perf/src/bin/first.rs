//! **What a module's calls cost the first time a process makes them.**
//!
//! ```text
//! first <module> <pool> <mint, or -> <in or out> <amount>
//! ```
//!
//! Makes the calls of `dad_perf::ops::FIRST_CALLS` on the module's
//! recorded case and prints, for each, its allocations, their bytes, its
//! account reads and its address derivations. Nothing of the module runs
//! in this process before the first of them: the pool and the amount come
//! as arguments, from a process that looked for them.
//!
//! A test starts this and compares what it prints with what the same
//! calls cost in a process that has made them before. A module that sets
//! something up once for the process pays for it here and not there.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use dad_perf::ops::{self, Known, FIRST_CALLS};
use dad_venue::{Address, Candidate, Mode};

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [name, pool, mint, way, asked] = args.as_slice() else {
        return Err("usage: first <module> <pool> <mint, or -> <in or out> <amount>".to_string());
    };
    let address = |word: &str| {
        word.parse::<Address>()
            .map_err(|_| format!("`{word}` is not an address"))
    };
    let known = Known {
        candidate: Candidate {
            pool: address(pool)?,
            mint: match mint.as_str() {
                "-" => None,
                mint => Some(address(mint)?),
            },
        },
        mode: match way.as_str() {
            "in" => Mode::ExactIn,
            "out" => Mode::ExactOut,
            _ => return Err(format!("`{way}` is neither in nor out")),
        },
        asked: asked
            .parse()
            .map_err(|_| format!("`{asked}` is not an amount"))?,
    };
    let module = ops::modules()
        .into_iter()
        .find(|module| module.name == name)
        .ok_or_else(|| format!("`{name}` is not a module that is measured"))?;
    let counts = ops::first_calls(&module, &known)?;
    for (call, counts) in FIRST_CALLS.iter().zip(counts) {
        println!(
            "{call} {} {} {} {}",
            counts.allocations, counts.bytes, counts.reads, counts.derivations
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("first: {why}");
            ExitCode::from(2)
        }
    }
}
