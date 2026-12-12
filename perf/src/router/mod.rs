//! **What the router's own parts cost**: the store, the index, the
//! search, the assembler, the sources and the shell, each measured on its
//! own, as [`crate::ops`] measures the modules.
//!
//! One area a file, `perf/src/router/<area>.rs`, with its counts in
//! `perf/tests/router_<area>.rs`. It makes its operations as
//! [`crate::ops`] does, with `Op::new`, `Op::fresh` and `Op::on`, which
//! the crate's modules may call. An area is registered here in the
//! change that adds it, with two lines and nothing else: its module, and
//! its function in [`AREAS`].
//!
//! Nothing here names a venue: an area measures the router on made-up
//! venues, pools and feeds, which the gate holds (`checks/gate.sh`).

use crate::ops::Op;

pub mod build;
pub mod burst;
pub mod cold;
pub mod index;
pub mod limit;
pub mod market;
pub mod memory;
pub mod request;
pub mod search;
pub mod selfcheck;
pub mod source;
pub mod store;

/// What an area registers: a function that adds its operations, in the
/// order of a request, to those it is handed.
pub type Area = fn(&mut Vec<Op>) -> Result<(), String>;

/// **The areas**, one line each, in the order of a request.
pub const AREAS: &[Area] = &[
    source::ops,
    store::ops,
    limit::ops,
    memory::ops,
    index::ops,
    burst::ops,
    search::ops,
    market::ops,
    build::ops,
    cold::ops,
    selfcheck::ops,
    request::ops,
];

/// **Every operation of the router's areas**, after those of
/// [`crate::ops::all`] in the table of `micro`.
pub fn all() -> Result<Vec<Op>, String> {
    let mut ops = Vec::new();
    for area in AREAS {
        area(&mut ops)?;
    }
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::{all, Area, AREAS};
    use crate::ops::{Counts, Op};

    /// A made-up area, as one registers: its operations, made here.
    fn made_up(ops: &mut Vec<Op>) -> Result<(), String> {
        ops.push(Op::new(
            "made-up.nothing",
            "a call that does nothing",
            |_| {},
        ));
        ops.push(Op::fresh(
            "made-up.fresh",
            "a call made again for every call",
            |_| Box::new(|_| {}),
        ));
        Ok(())
    }

    #[test]
    fn an_area_makes_its_operations_in_its_own_file_each_of_a_name_of_its_own() {
        let registered: Vec<String> = all().unwrap().into_iter().map(|op| op.name).collect();
        assert!(registered.len() >= AREAS.len());
        let mut names = registered.clone();
        names.sort();
        names.dedup();
        assert_eq!(
            names.len(),
            registered.len(),
            "a name twice: {registered:?}"
        );
        let area: Area = made_up;
        let mut ops = Vec::new();
        area(&mut ops).unwrap();
        let names: Vec<&str> = ops.iter().map(|op| op.name.as_str()).collect();
        assert_eq!(names, ["made-up.nothing", "made-up.fresh"]);
        let nothing = Counts {
            allocations: 0,
            bytes: 0,
            reads: 0,
            derivations: 0,
        };
        for op in &mut ops {
            assert_eq!(op.counts(), nothing, "{}", op.name);
        }
    }
}
