//! Lock-free reads of the router's state.
//!
//! One thread, the writer, changes the state; every other thread reads it
//! without waiting.
//!
//! - [`Cell`]: one immutable value behind an atomic pointer. The writer swaps
//!   in a new value with [`Cell::replace`]; a reader gets the old value or the
//!   new one, whole, for as long as it keeps it ([`Cell::load`],
//!   [`Cell::with`], [`Cell::lend`]).
//! - [`Slab`]: a growable array indexed by a `u32`. It grows in segments
//!   (segment `k` holds `4096 << k` slots) and never moves an element, so a
//!   reference stays valid while it grows.
//!
//! ```
//! use std::sync::Arc;
//! use dad_cells::Cell;
//!
//! let cell = Cell::new(Some(Arc::new(1u64)));
//! cell.replace(Some(Arc::new(2)));
//! assert_eq!(cell.with(|v| v.copied()), Some(2));
//! ```
//!
//! # Guarantees
//!
//! - Readers never wait for the writer and the writer never waits for readers.
//! - A replaced value is freed when its last reader drops it.
//!
//! # Limits
//!
//! - One writer per cell: [`Cell::replace`] is the writer's only call, and
//!   readers see values in the order that one thread wrote them.
//! - Prefer [`Cell::with`] on hot paths: [`Cell::load`] bumps a shared
//!   reference count that all readers contend on.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod cell;
mod slab;

pub use cell::{Cell, Lent};
pub use slab::Slab;

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
