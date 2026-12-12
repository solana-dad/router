//! **How many places of tick arrays this thread read from their bytes**:
//! every place a quote's or a spot answer's walk reads of an array the
//! pool did not work out when it was opened, or whose account is not
//! the one it worked it out from. What a test or a benchmark holds a path
//! to ("a quote of a pool that is followed reads no place"). Built with
//! the feature `count`, and for the crate's own tests. Off, nothing is
//! counted; on, no answer changes.

use std::cell::Cell;

thread_local! {
    static READ: Cell<u64> = const { Cell::new(0) };
}

/// The places this thread read from bytes since it started.
pub fn places_read() -> u64 {
    READ.with(Cell::get)
}

pub(crate) fn one() {
    READ.with(|n| n.set(n.get() + 1));
}
