//! What one call costs: time, allocations, account reads and address
//! derivations, measured per piece on the recorded conformance cases.
//!
//! A router answers in microseconds only if every piece does: opening a pool,
//! reopening it after a write, a quote, a leg, the instructions around it,
//! the message, the bytes. This workspace measures each piece alone and
//! reports, per call:
//!
//! - **time**: median and 99th percentile, in microseconds;
//! - **allocations**: count and bytes;
//! - **account reads** from the store;
//! - **address derivations** (program-derived addresses computed).
//!
//! ```text
//! cargo test                                    # the counts, exact
//! cargo run --release --bin micro               # the timing table
//! cargo run --release --bin micro -- --targets  # held to perf/budgets.txt
//! cargo run --release --bin micro -- --rounds 45 --budget-ms 10 --write-budgets <file>
//! cargo run --release --bin micro -- --rounds 45 --budget-ms 10 --budgets <file>
//! cargo run --release --bin memory -- --gib 1   # what held accounts cost
//! cargo run --release --bin versus -- --router ours=<url>  # our quotes against a reference's
//! cargo run --release --bin oracle -- <snapshot> <asks>      # the search against every route, on a snapshot
//! DAD_PERF_MEMORY_GB=4 cargo test --release --test router_memory -- \
//!     --ignored --nocapture resident            # the whole router under a limit
//! ```
//!
//! Modules: [`ops`] (the measured calls), [`route`] (a route on a module's
//! pool, shaped and built), [`chain`] (a recorded case held as a store would
//! hold it), [`measure`] (the clock), [`count`] (the counting allocator, crate
//! `dad-perf-count`).
//!
//! # Guarantees
//!
//! - Allocations, reads and derivations are exact: the same on every run and
//!   both profiles, for the pinned toolchain on a 64-bit target. `cargo test`
//!   holds them for every module in `venues/` (`tests/counts.rs`,
//!   `tests/first.rs`), so a change that adds an allocation or a derivation to
//!   a quote fails.
//!
//! # Limits
//!
//! - Time depends on the machine. `micro --targets` holds the hot path to the
//!   repository's targets (`budgets.txt`), each operation at its least
//!   disturbed of many short rounds, so that a shared machine gives the
//!   verdict a quiet one does; a file of a machine's own budgets is written
//!   and held there with `--write-budgets` and `--budgets`. No timing is in
//!   the gate.
//! - No venue program runs here: correctness is proved in `conformance/`.
//! - It is a separate workspace because the counting allocator needs `unsafe`;
//!   no shipped crate links it, and every other target here forbids `unsafe`.
//!   For the same reason this library runs no doctests.


pub use dad_perf_count as count;

pub mod chain;
pub mod decode;
pub mod measure;
pub mod ops;
pub mod route;
pub mod router;
pub mod versus;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}

/// See [`Nowhere`].
pub fn defect() {}
