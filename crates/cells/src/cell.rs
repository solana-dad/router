//! A cell: one pointer to a value that never changes, one writer.

use std::fmt;
use std::ops::Deref;
use std::sync::Arc;

use arc_swap::{ArcSwapOption, Guard};

/// A pointer to a value that never changes, or to nothing.
///
/// One thread, the writer, replaces the value; any thread reads it. A read
/// is whole: it is the value one replace put there, never part of two, and
/// it stays whole for as long as the reader keeps it, whatever the writer
/// does meanwhile. A reader never waits for the writer, the writer never
/// waits for a reader, and a read allocates nothing: a thread's first read
/// of any cell takes the slots it reads through, once, and keeps them.
///
/// - [`Cell::load`] gives the value with a reference of its own (one
///   reference count), to keep past the call;
/// - [`Cell::with`] lends it to a closure, with no reference count, for a
///   short look;
/// - [`Cell::lend`] lends it to the caller ([`Lent`]), with no reference
///   count either, for as long as a quote takes;
/// - [`Cell::replace`] is the writer's only call.
///
/// A hot path looks with [`Cell::with`]. A reference count is one counter
/// every reader of the cell changes: with eight readers on one cell, a
/// `load` took about 420 ns where a `with` took 18.
///
/// A value replaced is freed when the last reader that holds it lets it go.
pub struct Cell<T> {
    at: ArcSwapOption<T>,
}

impl<T> Cell<T> {
    /// A cell holding `value`.
    pub fn new(value: Option<Arc<T>>) -> Cell<T> {
        Cell {
            at: ArcSwapOption::new(value),
        }
    }

    /// The value, with a reference of its own.
    pub fn load(&self) -> Option<Arc<T>> {
        self.at.load_full()
    }

    /// `f` of the value, lent for the call. The writer may replace the
    /// value while `f` runs: `f` sees the one it was lent to the end, and
    /// the writer does not wait for it.
    pub fn with<R>(&self, f: impl FnOnce(Option<&T>) -> R) -> R {
        let held = self.at.load();
        f(held.as_deref())
    }

    /// The value, lent to the caller until the loan is dropped: as
    /// [`Cell::with`], with no reference count of its own. `None` where
    /// the cell is empty.
    pub fn lend(&self) -> Option<Lent<T>> {
        let held = self.at.load();
        held.is_some().then_some(Lent { held })
    }

    /// Puts `value` in the cell and gives back the one it replaces. The
    /// writer's only call: one thread replaces a cell's value, so that
    /// what a reader sees is the order that thread wrote in.
    pub fn replace(&self, value: Option<Arc<T>>) -> Option<Arc<T>> {
        self.at.swap(value)
    }
}

/// **A value of a cell, lent** ([`Cell::lend`]): the writer may replace it
/// meanwhile, and the loan stays the value it was lent. A thread has a few
/// places to note its loans in: while one is free a loan is a write to the
/// thread's own memory, and past them it takes a reference count. So a
/// loan is let go soon; what is kept is an [`Arc`] ([`Lent::kept`]).
pub struct Lent<T> {
    /// Never none.
    held: Guard<Option<Arc<T>>>,
}

impl<T> Lent<T> {
    /// The value, with a reference of its own.
    pub fn kept(this: Lent<T>) -> Arc<T> {
        match Guard::into_inner(this.held) {
            Some(value) => value,
            None => unreachable!("{EMPTY}"),
        }
    }
}

/// [`Cell::lend`] lends what is in a cell, and nothing where it is empty.
const EMPTY: &str = "a loan of an empty cell";

impl<T> Deref for Lent<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        match &*self.held {
            Some(value) => value,
            None => unreachable!("{EMPTY}"),
        }
    }
}

impl<T> Default for Cell<T> {
    /// An empty cell.
    fn default() -> Cell<T> {
        Cell::new(None)
    }
}

impl<T: fmt::Debug> fmt::Debug for Cell<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.with(|value| f.debug_tuple("Cell").field(&value).finish())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cell_gives_back_what_it_replaces() {
        let cell = Cell::default();
        assert!(cell.load().is_none());
        assert_eq!(cell.with(|v: Option<&u32>| v.copied()), None);
        assert!(cell.replace(Some(Arc::new(7))).is_none());
        let held = cell.load();
        assert_eq!(cell.replace(Some(Arc::new(8))).as_deref(), Some(&7));
        // A value replaced is still whole where a reader kept it.
        assert_eq!(held.as_deref(), Some(&7));
        assert_eq!(cell.with(|v| v.copied()), Some(8));
        assert_eq!(cell.replace(None).as_deref(), Some(&8));
        assert!(cell.load().is_none());
        assert_eq!(
            format!("{:?}", Cell::new(Some(Arc::new(3)))),
            "Cell(Some(3))"
        );
    }

    #[test]
    fn a_value_replaced_is_freed_by_its_last_reader() {
        let first = Arc::new(1u8);
        let cell = Cell::new(Some(first.clone()));
        let held = cell.load();
        assert_eq!(Arc::strong_count(&first), 3);
        drop(cell.replace(None));
        assert_eq!(Arc::strong_count(&first), 2);
        drop(held);
        assert_eq!(Arc::strong_count(&first), 1);
    }

    /// **A loan is the value lent, whole, and takes no reference of its
    /// own**: the writer replaces it meanwhile and the loan is what it was;
    /// freed with the last that holds it. More loans at once than a thread
    /// has places to note are each whole as well.
    #[test]
    fn a_loan_is_the_value_lent_with_no_reference_of_its_own() {
        let first = Arc::new(7u32);
        let cell = Cell::new(Some(first.clone()));
        let lent = cell.lend().expect("a value");
        assert_eq!((*lent, Arc::strong_count(&first)), (7, 2));
        assert_eq!(cell.replace(Some(Arc::new(8))).as_deref(), Some(&7));
        assert_eq!((*lent, cell.lend().as_deref()), (7, Some(&8)));
        drop(lent);
        assert_eq!(Arc::strong_count(&first), 1);

        let lent = cell.lend().expect("a value");
        let kept = Lent::kept(lent);
        assert!(cell.replace(None).is_some());
        assert_eq!((*kept, cell.lend().is_none()), (8, true));

        let cells: Vec<Cell<usize>> = (0..40).map(|n| Cell::new(Some(Arc::new(n)))).collect();
        let lent: Vec<_> = cells.iter().map(|cell| cell.lend()).collect();
        for (n, cell) in cells.iter().enumerate() {
            cell.replace(Some(Arc::new(100 + n)));
        }
        for (n, lent) in lent.iter().enumerate() {
            assert_eq!(lent.as_deref(), Some(&n));
        }
    }

    /// **No loan is a mix, and none outlives its value**: readers lend, hold
    /// a few loans at once and keep some, while a writer replaces; every
    /// value read is one that was put, whole, never older than one the
    /// reader saw before, and once all have let go every value but the last
    /// is freed.
    #[test]
    fn loans_under_a_writer_are_whole_and_let_their_values_go() {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

        struct Counted<'a>(u64, u64, &'a AtomicU64);
        impl Drop for Counted<'_> {
            fn drop(&mut self) {
                self.2.fetch_add(1, Ordering::Relaxed);
            }
        }

        let (freed, done) = (AtomicU64::new(0), AtomicBool::new(false));
        let cell = Cell::new(Some(Arc::new(Counted(0, !0, &freed))));
        let last = 20_000;
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    let mut seen = 0;
                    while !done.load(Ordering::Relaxed) {
                        let lent: [_; 10] = std::array::from_fn(|_| cell.lend());
                        for value in lent.iter().flatten() {
                            assert_eq!(value.0, !value.1);
                            assert!(value.0 >= seen);
                            seen = value.0;
                        }
                        if let Some(value) = lent.into_iter().flatten().next() {
                            let kept = Lent::kept(value);
                            assert!(kept.0 <= seen);
                        }
                    }
                });
            }
            for n in 1..=last {
                cell.replace(Some(Arc::new(Counted(n, !n, &freed))));
            }
            done.store(true, Ordering::Relaxed);
        });
        assert_eq!(freed.load(Ordering::Relaxed), last);
    }
}
