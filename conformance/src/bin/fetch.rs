//! Fetches the executables the cases name, by their hash.
//!
//! ```text
//! DAD_CONFORMANCE_RPC=<a node's URL> cargo run --bin fetch
//! ```
//!
//! A case names each program by the SHA-256 of its executable. This reads
//! the program from the chain and keeps its executable as
//! `programs/<sha256>.so` when the chain serves the bytes the case names.
//! When the chain has moved to another build the case is of a program
//! that no longer runs: record it again.
//!
//! With a URL every program is read from the chain, also one whose
//! executable is held, and every case's record of it (its hash, the slot
//! of its deploy, the length of its account) is held to the chain's: a
//! venue that deployed another build, or the same one again, or made its
//! account longer, is said, and the command fails. Without one nothing is
//! read from the network: the command says whether every executable is
//! held, and fails where one is not. The folders are the proofs' own
//! (`DAD_CONFORMANCE_CASES`, `DAD_CONFORMANCE_PROGRAMS`). The node is
//! asked through `curl`.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use dad_conformance::fetch::{fetch, Programs};
use dad_conformance::proof::{cases_dir, programs_dir};
use dad_conformance::rpc::Rpc;

fn main() -> ExitCode {
    if std::env::args().len() > 1 {
        eprintln!("usage: fetch, with DAD_CONFORMANCE_RPC set to a node's URL or not set");
        return ExitCode::from(2);
    }
    // The URL comes from the environment: an argument shows in the
    // machine's process list, and a URL can carry a key.
    let rpc = std::env::var("DAD_CONFORMANCE_RPC")
        .ok()
        .filter(|url| !url.is_empty())
        .map(Rpc::new);
    let chain = rpc.as_ref().map(|rpc| rpc as &dyn Programs);
    let said = fetch(chain, &cases_dir(), &programs_dir()).and_then(|report| {
        for line in &report.lines {
            if line.complaint {
                eprintln!("{}", line.text);
            } else {
                println!("{}", line.text);
            }
        }
        report.verdict()
    });
    match said {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("fetch: {why}");
            ExitCode::FAILURE
        }
    }
}
