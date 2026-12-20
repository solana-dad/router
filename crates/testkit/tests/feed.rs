//! A script says what its provider would, and runs through the `Feed`
//! trait: what is wanted, in order, through a sink that is full at times,
//! a live session closed when the feed is told to stop.

use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_source::{
    Abilities, BlockSeen, Event, Feed, GapCause, SessionOpened, SlotStatus, Stop, TxSeen, Want,
    WantCell, Why, WriteOrder,
};
use dad_testkit::accounts::{address, Chain, Mint};
use dad_testkit::feed::{Record, Script};
use dad_venue::Address;

const A: Address = address("an account");
const B: Address = address("another account");
const PROGRAM: Address = address("a program");

/// Every extra a provider can have, and replays from 150 slots back.
fn every_extra() -> Abilities {
    Abilities {
        transactions: true,
        block_meta: true,
        slot_parents: true,
        dead_slots: true,
        write_order: true,
        cause: true,
        gap_notice: true,
        from_slot: Some(150),
        ..Abilities::baseline()
    }
}

fn tx(slot: u64) -> TxSeen {
    TxSeen {
        signature: [1; 64],
        slot,
        index: 0,
        ok: true,
        keys: vec![A, PROGRAM],
        writable: vec![true, false],
        signers: None,
        instructions: Vec::new(),
        balances: Vec::new(),
    }
}

/// Two writes, a transaction, slots, a block, a hole of a parent never
/// seen and an announced one; a
/// reconnect that replays and the hole it knows of; a write in the new
/// session, a silence and a slot.
fn script(abilities: Abilities) -> Script {
    let account = Mint::spl(6).account();
    let mut write = dad_source::AccountWrite {
        key: A,
        owner: account.owner,
        lamports: account.lamports,
        data: account.data.clone(),
        slot: 10,
        order: WriteOrder::UNKNOWN,
        cause: None,
    };
    write.cause = Some([9; 8]);
    Script::new(abilities)
        .account(write)
        .write(B, &account, 10)
        .transaction(tx(10))
        .slot(10, Some(9), SlotStatus::Processed)
        .slot(11, Some(10), SlotStatus::Dead)
        .block(BlockSeen {
            slot: 10,
            height: 9,
            blockhash: [7; 32],
            unix_timestamp: Some(1_780_000_000),
        })
        .gap(8, 9, GapCause::ParentMissing)
        .gap(10, 12, GapCause::Announced)
        .close(Why::Broken)
        .open_from(Some(12))
        .gap(12, 13, GapCause::Detached)
        .write(A, &account, 13)
        .silent(Duration::from_millis(5))
        .slot(13, Some(12), SlotStatus::Confirmed)
}

/// The kinds of what a script says, in order.
fn kinds<'a>(events: impl Iterator<Item = &'a Event>) -> Vec<&'static str> {
    events
        .map(|event| match event {
            Event::Opened(_) => "opened",
            Event::Account(_) => "account",
            Event::Transaction(_) => "transaction",
            Event::Slot(_) => "slot",
            Event::Block(_) => "block",
            Event::Gap(_) => "gap",
            Event::Closed(_) => "closed",
        })
        .collect()
}

fn orders<'a>(events: impl Iterator<Item = &'a Event>) -> Vec<(u16, u64, Option<[u8; 8]>)> {
    events
        .filter_map(|event| match event {
            Event::Account(w) => Some((w.order.session(), w.order.sequence(), w.cause)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_script_says_what_its_provider_would() {
    let rich = script(every_extra());
    assert_eq!(
        kinds(rich.events()),
        [
            "opened",
            "account",
            "account",
            "transaction",
            "slot",
            "slot",
            "block",
            "gap",
            "gap",
            "closed",
            "opened",
            "gap",
            "account",
            "slot"
        ]
    );
    // Each session orders its own writes, from its first; a cause is
    // carried where the provider names one.
    assert_eq!(
        orders(rich.events()),
        [(1, 0, Some([9; 8])), (1, 1, None), (2, 0, None)]
    );
    assert_eq!(rich.session(), 2);
    let opened: Vec<_> = rich
        .events()
        .filter_map(|event| match event {
            Event::Opened(opened) => Some(*opened),
            _ => None,
        })
        .collect();
    assert_eq!(
        opened,
        [
            SessionOpened {
                session: 1,
                replays_from: None
            },
            SessionOpened {
                session: 2,
                replays_from: Some(12)
            }
        ]
    );

    // On the baseline: no order, no cause, no transaction, no parent, no
    // dead slot, no block, no hole of a parent nor announced one, no
    // replay; the hole a feed knows by itself is said all the same.
    let bare = script(Abilities::baseline());
    assert_eq!(
        kinds(bare.events()),
        ["opened", "account", "account", "slot", "closed", "opened", "gap", "account", "slot"]
    );
    assert_eq!(
        orders(bare.events()),
        [(0, 0, None), (0, 0, None), (0, 0, None)]
    );
    for event in bare.events() {
        match event {
            Event::Slot(slot) => assert_eq!(slot.parent, None),
            Event::Opened(opened) => assert_eq!(opened.replays_from, None),
            Event::Gap(gap) => assert_eq!(gap.cause, GapCause::Detached),
            _ => {}
        }
    }
}

/// Waits until `record` took `n` events, ten seconds at most.
fn taken(record: &Record, n: usize) {
    let until = Instant::now() + Duration::from_secs(10);
    while record.taken() < n {
        assert!(Instant::now() < until, "{} taken of {n}", record.taken());
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_script_runs_through_the_feed_trait() {
    // What is wanted is one account and the transactions of one program.
    let want = Arc::new(WantCell::new(Want {
        keys: vec![A],
        programs: vec![PROGRAM],
        ..Want::default()
    }));
    let feed: Box<dyn Feed> = Box::new(script(every_extra()));
    assert!(feed.abilities().write_order);
    let record = Record::full_every(2);
    let sink = Box::new(record.clone());
    let stop = Stop::new();
    let running = {
        let stop = stop.clone();
        std::thread::spawn(move || feed.run(want, sink, stop))
    };
    // All it says but the write of the other account; and then, live,
    // nothing until it is told to stop.
    taken(&record, 13);
    std::thread::sleep(Duration::from_millis(20));
    assert_eq!(record.taken(), 13);
    stop.stop();
    running.join().expect("the feed ran").expect("and stopped");
    let events = record.events();
    let written: Vec<Address> = events
        .iter()
        .filter_map(|event| match event {
            Event::Account(w) => Some(w.key),
            _ => None,
        })
        .collect();
    assert_eq!(written, [A, A]);
    assert_eq!(events.last(), Some(&Event::Closed(Why::Stopped)));
    assert_eq!(events.len(), 14);
}

#[test]
fn a_script_whose_session_closed_has_ended() {
    let mut chain = Chain::new();
    chain
        .put(B, Mint::spl(6).account())
        .put(A, Mint::spl(9).account());
    let script = Script::new(Abilities::baseline())
        .chain(&chain, 5)
        .close(Why::Ended);
    let record = Record::new();
    let want = Arc::new(WantCell::new(Want {
        keys: vec![A, B],
        ..Want::default()
    }));
    // On this thread: it returns by itself.
    Box::new(script)
        .run(want, Box::new(record.clone()), Stop::new())
        .unwrap();
    let events = record.events();
    assert_eq!(
        kinds(events.iter()),
        ["opened", "account", "account", "closed"]
    );
    let mut keys = [A, B];
    keys.sort_unstable();
    assert!(matches!(&events[1], Event::Account(w) if w.key == keys[0] && w.slot == 5));
    assert!(matches!(&events[2], Event::Account(w) if w.key == keys[1]));
    assert_eq!(events[3], Event::Closed(Why::Ended));
}

/// `script` panics: it says what no provider says.
fn refused(what: &str, script: impl FnOnce() -> Script) {
    let said = std::panic::catch_unwind(std::panic::AssertUnwindSafe(script));
    assert!(said.is_err(), "a script says {what}");
}

/// **A script says nothing no provider says**: nothing outside a session,
/// no session opened over an open one or closed twice, and no replay from
/// further back than its provider reaches.
#[test]
fn a_script_says_nothing_no_provider_would() {
    let account = Mint::spl(6).account();
    let closed = || Script::new(every_extra()).close(Why::Ended);
    refused("a write outside a session", || {
        closed().write(A, &account, 10)
    });
    refused("a transaction outside a session", || {
        closed().transaction(tx(10))
    });
    refused("a slot outside a session", || {
        closed().slot(10, None, SlotStatus::Processed)
    });
    refused("a hole outside a session", || {
        closed().gap(9, 10, GapCause::Detached)
    });
    refused("a block outside a session", || {
        closed().block(BlockSeen {
            slot: 10,
            height: 9,
            blockhash: [7; 32],
            unix_timestamp: None,
        })
    });
    refused("a session over an open one", || {
        Script::new(Abilities::baseline()).open()
    });
    refused("a session closed twice", || closed().close(Why::Ended));
    // Silence is no event: a provider is silent between two sessions.
    let between = closed().silent(Duration::from_millis(1)).open();
    assert_eq!(between.session(), 2);
    assert!(between.is_open() && !closed().is_open());

    // A provider that replays 150 slots, at slot 1,000: from 850, and not
    // from 849. One that does not replay replays nothing, from anywhere.
    let at = |abilities| {
        Script::new(abilities)
            .slot(1_000, Some(999), SlotStatus::Processed)
            .close(Why::Broken)
    };
    refused("a replay further back than it reaches", || {
        at(every_extra()).open_from(Some(849))
    });
    let replayed = at(every_extra()).open_from(Some(850));
    let bare = at(Abilities::baseline()).open_from(Some(0));
    for (script, replays_from) in [(replayed, Some(850)), (bare, None)] {
        let last = script.events().last().cloned();
        assert_eq!(
            last,
            Some(Event::Opened(SessionOpened {
                session: 2,
                replays_from
            }))
        );
    }
}
