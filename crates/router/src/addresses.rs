//! **What a thread that answers keeps between builds**: the assembler's
//! buffers ([`dad_assembler::BuildScratch`]), among them the wallets'
//! addresses it derived (their token accounts, and what a program keeps
//! of a wallet), 16,384 places in pairs, the less fresh of a pair
//! forgotten for a new key. A search asks a route's shape with them and a
//! build builds with them: a thread that builds for a wallet again
//! derives none of its accounts, and a made-up wallet's accounts are
//! derived once a thread.
//!
//! Nothing in it is an answer: what it remembers is what a derivation
//! gives, so a thread with a new one builds the same transaction.
//!
//! **What the addresses hold** ([`Atas::BYTES`] a thread once made) is
//! the part [`PART`] of the ledger, charged whole as the router starts
//! for every thread that may keep them ([`threads`]).

use std::cell::RefCell;

use dad_assembler::BuildScratch;
use dad_budget::{Bound, Ledger, PartSpec, Tier};
use dad_token::pda::Atas;

use crate::threads::{serve_workers, WORKERS};

thread_local! {
    static SCRATCH: RefCell<BuildScratch> = RefCell::new(BuildScratch::new());
}

/// **`f` with this thread's buffers.** A call inside `f` that asks for
/// them again (which the router's calls never do) is given buffers of its
/// own for the time of that call.
pub(crate) fn with<R>(f: impl FnOnce(&RefCell<BuildScratch>) -> R) -> R {
    SCRATCH.with(|kept| {
        if kept.try_borrow_mut().is_ok() {
            f(kept)
        } else {
            f(&RefCell::new(BuildScratch::new()))
        }
    })
}

/// The part's name.
pub(crate) const PART: &str = "addresses.threads";

/// **The threads that may keep the addresses**, on a machine of `cores`:
/// those that call [`with`], a quote's ([`crate::quote`]) and a build's
/// ([`crate::build`]): each worker the service answers on
/// ([`serve_workers`]), and each of the router's background workers
/// ([`WORKERS`]), whose tasks quote; and the writer, which lends its own to
/// the modules it opens pools with ([`crate::threads::Following`]).
pub(crate) fn threads(cores: usize) -> usize {
    serve_workers(cores) + WORKERS + 1
}

/// **The part the threads' addresses are**, on this machine: a fixed one,
/// [`Atas::BYTES`] for each thread that may keep them.
pub(crate) fn part() -> PartSpec {
    let cores = std::thread::available_parallelism().map_or(1, usize::from);
    PartSpec {
        name: PART,
        tier: Tier::Fixed,
        bound: Bound::Bytes((threads(cores) * Atas::BYTES) as u64),
    }
}

/// **Charges the part whole**, as the router starts: every thread's
/// addresses, an entry each, whether it answered yet or not.
pub(crate) fn charge(ledger: &Ledger) {
    if let Some(part) = ledger.part(PART) {
        let bytes = ledger.bound(part);
        let entries = u32::try_from(bytes / Atas::BYTES as u64).unwrap_or(u32::MAX);
        ledger.charge(part, entries, bytes);
    }
}
