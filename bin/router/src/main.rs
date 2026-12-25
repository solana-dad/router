//! The `dad-router` binary: the service with the repository's public modules,
//! on mimalloc.
//!
//! No arguments: settings come from the file named by `DAD_ROUTER_SETTINGS`
//! and the `DAD_ROUTER_*` variables (see `docs/settings.md`). It logs one JSON
//! object per line to standard output, serves `/health` and `/ready` on
//! `listen.api` and `/metrics` and `/ready` on `listen.metrics`, exits 0 after
//! `SIGTERM` or `SIGINT`, and 1 if it could not start.

#![forbid(unsafe_code)]

use std::process::ExitCode;

/// The allocator: the system's kept the buffers of replaced accounts and
/// pool states as holes, many times the bytes the router held; mimalloc
/// gives them back.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() -> ExitCode {
    dad_service::main(dad_modules::public)
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
