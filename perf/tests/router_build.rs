//! **What a build costs, exactly**: the allocations, their bytes and the
//! derivations of each build and shape measured, held here: a build
//! derives nothing.
//!
//! A leg of the kit, built alone, derives the trader's two token accounts,
//! as a module's does; a build whose thread built for the wallet before
//! derives none: its thread's memory is lent to the legs
//! ([`dad_token::pda::Atas::lent`]). A build for a wallet the thread
//! never built for derives each of its accounts once. The encoder still
//! checks the parsed wire against its builder, without allocating a
//! second builder. A searched plan and the accounts between its steps
//! are bounded lists. A kept leg is borrowed, and an owned leg lends
//! its instruction data to the envelope without copying it.
//!
//! Time is read by `micro`, not here: the build's own part, its legs
//! left out, is within 25, 40 and 55 µs for one, two and three steps
//! (about 5, 8.5 and 12 µs on a quiet machine). A leg that derives its
//! wallet's accounts is 20 µs more a step; with the thread's memory lent
//! to it, next to nothing.

#![forbid(unsafe_code)]

use dad_perf::ops::Op;
use dad_perf::router::build;

/// Each operation, its allocations, their bytes and its derivations;
/// none reads an account it is handed.
const HELD: [(&str, u64, u64, u64); 12] = [
    ("build.one-step", 23, 7_221, 0),
    ("build.two-steps", 30, 9_090, 0),
    ("build.three-steps", 39, 13_203, 0),
    ("build.one-step.wrapped", 41, 9_685, 0),
    ("build.split", 39, 13_818, 0),
    ("build.legs.one-step", 5, 624, 2),
    ("build.legs.two-steps", 10, 1_248, 4),
    ("build.legs.three-steps", 15, 1_872, 6),
    ("build.two-steps.new-wallet", 29, 7_870, 3),
    ("build.pair", 94, 22_836, 0),
    ("shape.one-step", 27, 6_839, 6),
    ("shape.one-step.kept", 22, 5_336, 0),
];

fn ops() -> Vec<Op> {
    let mut ops = Vec::new();
    build::ops(&mut ops).expect("the build's operations");
    ops
}

#[test]
fn each_build_allocates_and_derives_what_it_held() {
    let mut ops = ops();
    let names: Vec<&str> = ops.iter().map(|op| op.name.as_str()).collect();
    let held: Vec<&str> = HELD.iter().map(|(name, ..)| *name).collect();
    assert_eq!(names, held);
    let mut wrong = Vec::new();
    for (op, (name, allocations, bytes, derivations)) in ops.iter_mut().zip(HELD) {
        let counts = op.counts();
        let counted = (
            counts.allocations,
            counts.bytes,
            counts.derivations,
            counts.reads,
        );
        if counted != (allocations, bytes, derivations, 0) {
            wrong.push(format!("{name}: {counts:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// **A build derives nothing**: the gates of the route's two ends, the
/// accounts it creates and those its legs name are read from the thread's
/// memory, which its legs alone are not lent. A shape whose legs are kept
/// derives nothing either, and neither does a pair's build, its search
/// and the shapes it asks included. For a new wallet, a build derives
/// each of its accounts once.
#[test]
fn a_build_derives_nothing_its_thread_remembers() {
    let mut ops = ops();
    let mut derived = |name: &str| {
        ops.iter_mut()
            .find(|op| op.name == name)
            .unwrap_or_else(|| panic!("{name} is measured"))
            .counts()
            .derivations
    };
    for (steps, alone) in [("one-step", 2), ("two-steps", 4), ("three-steps", 6)] {
        assert_eq!(derived(&format!("build.{steps}")), 0, "{steps}");
        assert_eq!(derived(&format!("build.legs.{steps}")), alone, "{steps}");
    }
    // From wrapped SOL, nothing known: two creations, the gates, the
    // wrap, and its leg.
    assert_eq!(derived("build.one-step.wrapped"), 0);
    // A wallet the thread never built for: each of its three accounts
    // once, though its legs name four and the gates two of them again.
    assert_eq!(derived("build.two-steps.new-wallet"), 3);
    // A pair: its search, the shapes it asks, its build.
    assert_eq!(derived("build.pair"), 0);
    assert_eq!(derived("shape.one-step.kept"), 0);
}
