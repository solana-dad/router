//! **What a quote request costs, exactly**: the allocations of its
//! reading, its writing and the whole hot request, held here; none reads
//! an account or derives an address.
//!
//! **As the service serves it** (`request.served.*`): the service's own
//! decoder of the query and the wire's reading (23); and the whole
//! request, quoted by `Router::quote_request` on a router the service's
//! way (its id, its record put in the log's ring, no ticket), its answer
//! written and its response's bytes made: 74 for one step, 87 for two,
//! one more at most where the answer's time is a digit longer; its legs'
//! token accounts are those its thread remembers. Its search allocates
//! nothing: it runs in the buffers its thread keeps between requests.
//!
//! **Build requests** (`request.build.*`) serialize an unsigned v1
//! transaction with the blockhash in memory, without reading the wallet.
//!
//! **The parts alone** (`request.read.*`, `request.write`,
//! `request.quote.hot*`), on the search area's market: reading a query
//! with a borrowing decoder allocates the map its pairs are read through
//! and its request's texts (11); a body, the two mints' texts (2); writing an
//! answer of two steps allocates the answer's texts (every amount and
//! address is a string on the wire) and its bytes (32). The search between them allocates nothing once
//! its buffers have grown (`router_search`). Time is read by `micro`, not
//! here: the hot request is budgeted 50 µs, its read 5, its search 25
//! (a memo's hit), its writing 10.

#![forbid(unsafe_code)]

use std::sync::Mutex;

use dad_perf::ops::Op;
use dad_perf::router::request;

/// The tests of this file one at a time: the allocator's counts are
/// every thread's.
static ONE: Mutex<()> = Mutex::new(());

/// Each operation and its allocations.
const HELD: [(&str, u64); 10] = [
    ("request.served.read", 23),
    ("request.served.one-step", 77),
    ("request.build.pair", 171),
    ("request.build.hot", 190),
    ("request.served.two-steps", 90),
    ("request.read.query", 11),
    ("request.read.body", 2),
    ("request.write", 32),
    ("request.quote.hot.memo-hit", 43),
    ("request.quote.hot", 43),
];

fn ops() -> Vec<Op> {
    let mut ops = Vec::new();
    request::ops(&mut ops).expect("the request's operations");
    ops
}

#[test]
fn each_part_of_a_quote_request_allocates_what_it_held() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut ops = ops();
    let names: Vec<&str> = ops.iter().map(|op| op.name.as_str()).collect();
    let held: Vec<&str> = HELD.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, held);
    let mut wrong = Vec::new();
    for (op, (name, allocations)) in ops.iter_mut().zip(HELD) {
        let counts = op.counts();
        // A served answer carries the time it took, whose text is a digit
        // longer or shorter from one call to the next, and with it the
        // growths of the buffer it is written into: one allocation more
        // at most.
        let most = match name {
            "request.served.one-step" | "request.served.two-steps" => allocations + 1,
            _ => allocations,
        };
        if !(allocations..=most).contains(&counts.allocations)
            || (counts.derivations, counts.reads) != (0, 0)
        {
            wrong.push(format!("{name}: {counts:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// **A hot request allocates its reading and its writing, and nothing
/// for its search**.
#[test]
fn a_hot_request_allocates_its_reading_and_its_writing_alone() {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut ops = ops();
    let mut allocated = |name: &str| {
        ops.iter_mut()
            .find(|op| op.name == name)
            .unwrap_or_else(|| panic!("{name} is measured"))
            .counts()
            .allocations
    };
    let parts = allocated("request.read.query") + allocated("request.write");
    assert_eq!(allocated("request.quote.hot"), parts);
    assert_eq!(allocated("request.quote.hot.memo-hit"), parts);
}
