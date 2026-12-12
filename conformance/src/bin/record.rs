//! Records a case: one pool and what its swaps read, at one slot.
//!
//! ```text
//! DAD_CONFORMANCE_RPC=<a node's URL> cargo run --bin record -- <venue> <pool or mint> <case name> [<address>...]
//! ```
//!
//! The pool is opened by its venue's module, quoted both ways over a
//! ladder of amounts, and a leg is built for each quote: every account the
//! module asks for or names in an instruction is read from the chain,
//! again and again until one request, which is one slot, answers for all
//! of them. What the chain does not have at that slot is written down as
//! absent. Each program is named by the hash of its executable, which is
//! kept in the programs folder and not in the case. The folders are the
//! proofs' own (`DAD_CONFORMANCE_CASES`, `DAD_CONFORMANCE_PROGRAMS`).
//!
//! The addresses after the case's name are read at the same slot and
//! kept with the case: accounts a proof of the case reads that no quote
//! and no leg of the module names (the pool a complete curve migrated
//! into is one).

#![forbid(unsafe_code)]

use std::process::ExitCode;

use dad_conformance::proof::{cases_dir, programs_dir};
use dad_conformance::record::record;
use dad_conformance::rpc::Rpc;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [venue, address, name, also @ ..] = args.as_slice() else {
        eprintln!(
            "usage: record <venue> <pool or mint> <case name> [<address>...], with \
             DAD_CONFORMANCE_RPC set"
        );
        return ExitCode::from(2);
    };
    // The URL comes from the environment: an argument shows in the
    // machine's process list, and a URL can carry a key.
    let Ok(url) = std::env::var("DAD_CONFORMANCE_RPC") else {
        eprintln!("record: DAD_CONFORMANCE_RPC is not set to a node's URL");
        return ExitCode::from(2);
    };
    let rpc = Rpc::new(url);
    match record(
        &rpc,
        venue,
        address,
        also,
        &cases_dir().join(name),
        &programs_dir(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("record: {why}");
            ExitCode::FAILURE
        }
    }
}
