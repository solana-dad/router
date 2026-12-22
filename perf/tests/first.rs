//! **A module's first calls cost what its later ones do.**
//!
//! The table of `counts.rs` counts a call after it was made once, in a
//! process that built every operation first. A module that sets something
//! up the first time it is called (a `OnceLock` filled by a quote, a
//! thread-local table) passes there: the fixture paid for it. The
//! contract says a module has no such state. This holds it to that.
//!
//! For every module, the calls of `FIRST_CALLS` (open, reads, a quote and
//! a leg each way, reopen, what an amount is worth at the spot rate each
//! way) are made in that order on a pool just opened, each counted alone,
//! in three places:
//!
//! - here, where the module was called before;
//! - in a thread that never called it;
//! - in a process that never called it (the binary `first`, whose first
//!   call of the module is the first of these).
//!
//! The three must agree, call by call, on allocations, bytes, account
//! reads and address derivations.
//!
//! # What this catches, and what it does not
//!
//! Caught: an allocation, an account read or an address derivation that
//! one of those nine calls makes once for a thread or once for a
//! process, on the module's recorded case. It is charged to the first
//! call that makes it, which is where the difference shows.
//!
//! Not caught:
//!
//! - what is set up once and costs none of the four numbers: a table
//!   computed into a static without allocating costs time only;
//! - what only another call sets up (an exact-out quote, `quote_after`,
//!   `derive`, `row`), or only another kind of pool or mint than the case
//!   holds;
//! - what a process sets up before any call of the module, as it starts:
//!   it is paid in all three places alike.

#![forbid(unsafe_code)]

use std::process::Command;

use dad_perf::ops::{self, Counts, Known, Module, FIRST_CALLS};

/// What the binary `first` prints for `module` in a process of its own.
fn in_a_new_process(module: &Module, known: &Known) -> Vec<Counts> {
    let mint = known
        .candidate
        .mint
        .map_or("-".to_string(), |mint| mint.to_string());
    let out = Command::new(env!("CARGO_BIN_EXE_first"))
        .args([
            module.name,
            &known.candidate.pool.to_string(),
            &mint,
            &known.spend.to_string(),
        ])
        .output()
        .expect("the binary `first` starts");
    assert!(
        out.status.success(),
        "{}: {}",
        module.name,
        String::from_utf8_lossy(&out.stderr)
    );
    let text = String::from_utf8(out.stdout).expect("numbers and names");
    let lines: Vec<&str> = text.lines().collect();
    let calls = ops::calls_of(module.name, &FIRST_CALLS);
    assert_eq!(lines.len(), calls.len(), "{text}");
    lines
        .iter()
        .zip(calls)
        .map(|(line, call)| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let number = |at: usize| words[at].parse::<u64>().expect("a count");
            assert_eq!((words.len(), words[0]), (5, call), "{line}");
            Counts {
                allocations: number(1),
                bytes: number(2),
                reads: number(3),
                derivations: number(4),
            }
        })
        .collect()
}

/// **The first calls of a thread and of a process cost what they cost
/// here**, for every module, call by call. Every difference is listed.
#[test]
fn a_modules_first_calls_cost_what_its_later_ones_do() {
    let mut wrong = Vec::new();
    for module in ops::modules() {
        // Finding the pool and the amount calls the module: this thread
        // and this process are past their first calls from here on.
        let known = ops::known(&module).unwrap();
        let here = ops::first_calls(&module, &known).unwrap();
        let calls = ops::calls_of(module.name, &FIRST_CALLS);
        assert_eq!(here.len(), calls.len());
        assert_eq!(
            ops::first_calls(&module, &known).unwrap(),
            here,
            "{}: the same calls, counted twice here",
            module.name
        );
        let thread = std::thread::spawn(move || ops::first_calls(&module, &known))
            .join()
            .unwrap()
            .unwrap();
        let process = in_a_new_process(&module, &known);
        for (place, first) in [("thread", thread), ("process", process)] {
            for ((call, first), later) in calls.iter().zip(first).zip(&here) {
                if first != *later {
                    wrong.push(format!(
                        "{}.{call}: the first of a {place} is {first:?}; here, where the module \
                         was called before, {later:?}",
                        module.name
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "a module keeps something it set up on its first call:\n{}",
        wrong.join("\n")
    );
}

/// The sequence is the one the table's rows are of: its first call is the
/// module's `open`, and where a module's pool keeps what it derives, the
/// calls after the first that walks derive nothing more. Without this the
/// test above could compare three empty lists.
#[test]
fn the_first_calls_are_the_calls_of_the_table() {
    let mut ops = ops::all().unwrap();
    for module in ops::modules() {
        let known = ops::known(&module).unwrap();
        let first = ops::first_calls(&module, &known).unwrap();
        let open = ops
            .iter_mut()
            .find(|op| op.name == format!("{}.open", module.name))
            .unwrap()
            .counts();
        assert_eq!(first[0], open, "{}", module.name);
        // A pool is opened by reading at least its own account.
        assert!(first[0].reads >= 1, "{}", module.name);
        // A quote reads the accounts the table's quote of a pool just
        // opened reads, which on a pool whose own account holds all it is
        // priced on is none, and allocates nothing.
        let ways = ops::ways(module.name);
        let first_of = |call: String| {
            let calls = ops::calls_of(module.name, &FIRST_CALLS);
            &first[calls.iter().position(|of| **of == call).unwrap()]
        };
        for side in ways {
            let quote = first_of(format!("quote.{side}"));
            let opened = ops
                .iter_mut()
                .find(|op| op.name == format!("{}.quote.{side}.opened", module.name))
                .unwrap()
                .counts();
            assert_eq!(quote.reads, opened.reads, "{}: {side}", module.name);
            assert_eq!(quote.allocations, 0, "{}", module.name);
        }
        // A leg is an instruction: it allocates.
        for side in ways {
            let leg = first_of(format!("leg.{side}"));
            assert!(leg.allocations >= 1, "{}", module.name);
        }
        // What an amount is worth at the spot rate is the table's row,
        // the first time too: it allocates and derives nothing.
        for side in ways {
            let worth = first_of(format!("at_spot.{side}"));
            let row = ops
                .iter_mut()
                .find(|op| op.name == format!("{}.at_spot.{side}", module.name))
                .unwrap()
                .counts();
            assert_eq!(*worth, row, "{}: {side}", module.name);
            assert_eq!(
                (worth.allocations, worth.derivations),
                (0, 0),
                "{}",
                module.name
            );
        }
    }
}
