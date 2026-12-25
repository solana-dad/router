//! One ledger of the bytes the router holds in memory. No dependencies.
//!
//! Everything the router keeps (accounts, opened pools, memos, queues) is a
//! part of one [`Ledger`]. A part reports what it holds as entries come and go
//! ([`Ledger::charge`], [`Ledger::credit`], [`Ledger::evicted`]); the ledger
//! says how much it may hold ([`Ledger::bound`]) and how far over it is
//! ([`Ledger::over`]).
//!
//! All bounds derive from one number, `DAD_ROUTER_MEMORY_MAX_GB` ([`Limit`]).
//! With a limit of `L` GiB the counted parts share `B = (L - 5%) / 1.38`; the
//! rest is for the allocator and uncounted memory. Parts come in three
//! [`Tier`]s:
//!
//! - **fixed**: its own bound in bytes, the same at any limit;
//! - **memo**: a share of `B` (3.5% for all memos together), forgotten first;
//! - **state**: what is left of `B`, shared by the whole tier, which forgets
//!   as one in order of freshness.
//!
//! # Guarantees
//!
//! - A part never refuses an entry for being full: it evicts the least fresh
//!   first. A refusal is a bug; it is counted ([`Ledger::refused`]) and named
//!   in the [`Report`], which readiness reads.
//! - The kernel's figure of resident memory is fed back
//!   ([`Ledger::resident`]). Above 90% of `L` it scales down what the parts
//!   may count, so the process stays under `L` however far the per-entry
//!   estimates are off.
//!
//! # Limits
//!
//! - With no limit set the state tier is unbounded, and the other parts keep
//!   the bounds they would have at 8 GiB.
//! - The only I/O is reading the limit's environment variable.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod ledger;
mod limit;
mod report;

pub use ledger::{
    Bound, Ledger, PartId, PartSpec, Tier, FACTOR, HEADROOM_PERCENT, MEMO_BPS_MAX,
    OBSERVE_FROM_PERCENT, ROOM_PERCENT, UNDECLARED_MOST, UNLIMITED_AS,
};
pub use limit::{BudgetError, Limit, LimitWhy, GIB, VARIABLE};
pub use report::{Memory, PartReport, Report};

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
