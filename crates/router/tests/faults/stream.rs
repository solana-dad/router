//! **Faults of the stream**: closed, silent, a hole said or not, a slot
//! the chain left, a drop on a provider that replays, a queue that stays
//! full. Each on a made-up feed and, but the last, on a played provider.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_api::Code;
use dad_source::{Abilities, Event, Gap, GapCause, Read, SlotStatus, Why};
use dad_source_replay::{Fault, Pace, Replay, Script};
use dad_venue::{Account, Address};

use super::node::hand;
use super::*;
use crate::ctx::Task;

/// The pools written before and after a fault: 4 to 7.
fn after(s: u64) -> Vec<u8> {
    vec![(s % 4) as u8 + 4]
}

/// The pools written in a fault: 0 to 3, written by nothing after it.
fn during(s: u64) -> Vec<u8> {
    vec![(s % 4) as u8]
}

/// The made-up chain of a fault over `fault`: the genesis, ten slots,
/// the fault's slots writing the pools 0 to 3, twenty slots after it.
fn chain(fault: (u64, u64)) -> Vec<Event> {
    let mut events = genesis();
    events.extend(slots(FIRST + 1, fault.0 - 1, after));
    events.extend(slots(fault.0, fault.1, during));
    events.extend(slots(fault.1 + 1, fault.1 + 20, after));
    events
}

/// The slots a fault takes.
const FAULT: (u64, u64) = (FIRST + 11, FIRST + 20);

/// Whether `code` was said at any look within `time`.
fn said_within(router: &Router, code: Code, time: Duration) -> bool {
    let until = Instant::now() + time;
    let mut said = false;
    while Instant::now() < until {
        said |= says(router, code);
        std::thread::sleep(Duration::from_millis(5));
    }
    said
}

/// The events of `events` of the slots `slots`, and the others.
fn split(events: &[Event], slots: (u64, u64)) -> (Vec<Event>, Vec<Event>, Vec<Event>) {
    let of = |e: &Event| match e {
        Event::Account(w) => Some(w.slot),
        Event::Transaction(t) => Some(t.slot),
        Event::Slot(s) => Some(s.slot),
        _ => None,
    };
    let (mut before, mut within, mut later) = (Vec::new(), Vec::new(), Vec::new());
    for e in events {
        match of(e) {
            Some(s) if s < slots.0 => before.push(e.clone()),
            Some(s) if s <= slots.1 => within.push(e.clone()),
            Some(_) => later.push(e.clone()),
            None => before.push(e.clone()),
        }
    }
    (before, within, later)
}

/// A played provider of `events`, `step_us` apart, with `script`.
fn played(
    name: &str,
    abilities: Abilities,
    events: &[Event],
    step_us: u64,
    script: Script,
) -> Router {
    let replay = Replay::new(recording(
        name,
        abilities,
        events,
        step_us,
        &BTreeMap::new(),
    ))
    .script(script)
    .pace(Pace::Recorded {
        speed: NonZeroU32::MIN,
    });
    let (feed, reader) = replay.start();
    start(Box::new(feed), Arc::new(reader), settings())
}

/// **The stream closed for 20 s**: the writes the chain made meanwhile
/// are read again from the node once the feed is back, and the feed is
/// never silent, 20 s being under 60 (here 200 ms under 600). Red
/// without the repairs' reads: the pools written while it was closed
/// keep their old bytes.
#[test]
fn a_stream_closed_20_s_is_repaired_and_never_silent() {
    let events = chain(FAULT);
    let (before, lost, later) = split(&events, FAULT);
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    hands.say(Event::Closed(Why::Ended));
    for e in lost {
        hands.lose(e);
    }
    assert!(!said_within(
        &router,
        Code::FeedSilent,
        Duration::from_millis(200)
    ));
    hands.say(opened(2, None));
    hands.all(later);
    settles(&router, &hands.node, 10);
    assert!(counter(&router, "dad_router_gaps_total{cause=\"detached\"}") >= 1);
    router.stop();

    // Played: the cut spans the fault's ten slots, 200 ms.
    let chain = truth(&events);
    let router = played(
        "closed",
        abilities(),
        &events,
        4_000,
        Script::new().with(Fault::Cut {
            after: FAULT.0 - 1,
            resume: FAULT.1 + 1,
        }),
    );
    let silent = said_within(&router, Code::FeedSilent, Duration::from_millis(900));
    settles(&router, &chain, 10);
    assert!(!silent);
    router.stop();
}

/// **A feed cut while the chain goes on is red `store_behind` within a
/// few slots, not at a minute** (with the feed cut, quotes were served
/// on frozen prices for 60 s, until `feed_silent`). The feed quiet with the chain stopped, the node at the
/// store's head: green. The stream closed, three slots made on the node
/// alone, then seven more once the node was asked: `store_behind` before
/// `feed_silent` (here 600 ms), and every quote refused; the feed back:
/// green, and what the chain wrote meanwhile read again. Red without the
/// rule: green until `feed_silent`.
#[test]
fn a_feed_cut_while_the_chain_goes_on_is_red_within_a_few_slots() {
    let events = chain(FAULT);
    let (before, lost, later) = split(&events, FAULT);
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    assert!(!said_within(
        &router,
        Code::StoreBehind,
        Duration::from_millis(400)
    ));
    hands.say(Event::Closed(Why::Ended));
    let first_three = |e: &Event| match e {
        Event::Account(w) => w.slot < FAULT.0 + 3,
        Event::Transaction(t) => t.slot < FAULT.0 + 3,
        Event::Slot(s) => s.slot < FAULT.0 + 3,
        _ => true,
    };
    let (early, late): (Vec<Event>, Vec<Event>) = lost.into_iter().partition(first_three);
    for e in early {
        hands.lose(e);
    }
    let asked = hands.node.asked_of(&CLOCK_SYSVAR);
    assert!(within(2, || hands.node.asked_of(&CLOCK_SYSVAR) > asked));
    assert!(!says(&router, Code::StoreBehind), "3 slots behind");
    for e in late {
        hands.lose(e);
    }
    assert!(within(2, || says(&router, Code::StoreBehind)));
    let reds = reds(&router.ready());
    assert!(!reds.contains(&Code::FeedSilent), "{reds:?}");
    assert!(!router.ready().ready());
    hands.say(opened(2, None));
    hands.all(later);
    assert!(within(5, || !says(&router, Code::StoreBehind)));
    settles(&router, &hands.node, 10);
    router.stop();
}

/// **A feed that speaks late is red `store_behind` until it catches up**
/// (a writer that cannot keep up answers on prices of long ago while slots
/// still come). Sixty
/// slots made on the node, the feed bringing the first of them one by one:
/// red though it is never quiet, every other red green; the rest brought:
/// green, with nothing to read again. The node asked meanwhile for its slot
/// alone: the store's `Clock` stays the feed's. Red without the rule: green
/// all along.
#[test]
fn a_feed_that_speaks_late_is_red_until_it_catches_up() {
    let mut before = genesis();
    before.extend(slots(FIRST + 1, FIRST + 10, after));
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    let late: Vec<Vec<Event>> = (FIRST + 11..=FIRST + 70)
        .map(|s| slots(s, s, after))
        .collect();
    for e in late.iter().flatten() {
        hands.lose(e.clone());
    }
    let mut late = late.into_iter();
    let mut said = false;
    for events in late.by_ref().take(20) {
        for e in events {
            hands.say(e);
        }
        std::thread::sleep(Duration::from_millis(30));
        said |= says(&router, Code::StoreBehind);
    }
    assert!(said, "{:?}", router.ready());
    assert_eq!(reds(&router.ready()), [Code::StoreBehind]);
    for e in late.flatten() {
        hands.say(e);
    }
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    settles(&router, &hands.node, 10);
    router.stop();
}

/// **One wrong slot from the node is gone at its next answer**: the feed
/// speaking, the node states once a slot far past the chain: red until it
/// answers again, then green, and green too in the pauses of the feed that
/// follow, the node level with the store. Red without the rule: the highest
/// slot ever stated kept, `store_behind` at every pause.
#[test]
fn one_wrong_slot_from_the_node_is_gone_at_its_next_answer() {
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(genesis());
    hands.all(slots(FIRST + 1, FIRST + 10, after));
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    let mut slot = FIRST + 10;
    let mut speak = |until: &dyn Fn() -> bool| {
        (0..200).any(|_| {
            slot += 1;
            hands.all(slots(slot, slot, after));
            std::thread::sleep(Duration::from_millis(20));
            until()
        })
    };
    speak(&|| !says(&router, Code::StoreBehind));
    // Stated again until it is seen: another task's read may take it.
    assert!(speak(&|| {
        hands.node.answer_ahead(5_000_000);
        says(&router, Code::StoreBehind)
    }));
    hands.node.answer_ahead(0);
    assert!(speak(&|| !says(&router, Code::StoreBehind)));
    assert!(!said_within(
        &router,
        Code::StoreBehind,
        Duration::from_millis(400)
    ));
    router.stop();
}

/// **The socket silent for 90 s**: the session dies by itself after 15 s
/// and connects again, still with no slot; at 60 s readiness is red
/// `feed_silent`, not before (here 150, 600 and 900 ms); once slots come
/// it is green, and what the chain wrote meanwhile is read again. Red
/// without the rule: no red, or a red at once.
#[test]
fn a_feed_silent_90_s_is_red_from_60_s_and_green_once_slots_come() {
    let events = chain(FAULT);
    let (before, lost, later) = split(&events, FAULT);
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    let quiet = Instant::now();
    for e in lost {
        hands.lose(e);
    }
    std::thread::sleep(Duration::from_millis(150));
    hands.say(Event::Closed(Why::Silent));
    hands.say(opened(2, None));
    assert!(!said_within(
        &router,
        Code::FeedSilent,
        Duration::from_millis(250)
    ));
    assert!(within(2, || says(&router, Code::FeedSilent)));
    std::thread::sleep(Duration::from_millis(900).saturating_sub(quiet.elapsed()));
    hands.all(later);
    assert!(within(2, || !says(&router, Code::FeedSilent)));
    settles(&router, &hands.node, 10);
    router.stop();

    // Played: 900 ms with nothing between the fault's slots and the next.
    let mut paced = Vec::new();
    let mut at = 0;
    for e in &events {
        let slot = match e {
            Event::Slot(s) => Some(s.slot),
            _ => None,
        };
        at += if slot == Some(FAULT.1 + 1) {
            900_000
        } else {
            1_000
        };
        paced.push((at, e.clone()));
    }
    let chain = truth(&events);
    let dir = folder("silent");
    let mut w = dad_source_replay::Writer::create(
        &dir,
        &Header {
            abilities: abilities(),
        },
    )
    .expect("a recording");
    for (at_us, event) in paced {
        w.put(&Record::Event { at_us, event }).expect("put");
    }
    let rec = Recording::open(&w.finish().expect("written")).expect("opens");
    let (feed, reader) = Replay::new(rec)
        .pace(Pace::Recorded {
            speed: NonZeroU32::MIN,
        })
        .start();
    let router = start(Box::new(feed), Arc::new(reader), settings());
    assert!(within(5, || says(&router, Code::FeedSilent)));
    assert!(within(5, || !says(&router, Code::FeedSilent)));
    settles(&router, &chain, 10);
    router.stop();
}

/// **A hole the stream announces** is repaired by its blocks: the keys
/// the slots' transactions wrote, those held read again. Red without the
/// repairs: the pools the hole wrote keep their old bytes; red where the
/// writer is not told that the node gives blocks: read again instead.
#[test]
fn a_hole_the_stream_announces_is_repaired_by_its_blocks() {
    let events = chain(FAULT);
    let (before, lost, later) = split(&events, FAULT);
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    // The first session's own hole repaired first, so that this one is a
    // repair of its own.
    settles(&router, &hands.node, 10);
    for e in lost {
        hands.lose(e);
    }
    hands.say(Event::Gap(Gap {
        last: FAULT.0 - 1,
        resume: FAULT.1 + 1,
        cause: GapCause::Announced,
    }));
    hands.all(later);
    settles(&router, &hands.node, 10);
    assert_eq!(
        counter(&router, "dad_router_repairs_total{how=\"blocks\"}"),
        1
    );
    assert!(counter(&router, "dad_router_gaps_total{cause=\"announced\"}") >= 1);
    router.stop();

    let chain = truth(&events);
    let router = played(
        "announced",
        abilities(),
        &events,
        200,
        Script::new().with(Fault::Withhold {
            first: FAULT.0,
            last: FAULT.1,
            notice: true,
        }),
    );
    settles(&router, &chain, 10);
    assert!(counter(&router, "dad_router_gaps_total{cause=\"announced\"}") >= 1);
    router.stop();
}

/// **A whole slot withheld, with no notice**: the next slot's parent was
/// never seen, a hole, repaired. Red without the repairs.
#[test]
fn a_slot_withheld_with_no_notice_is_a_hole_repaired() {
    let silent = Abilities {
        gap_notice: false,
        ..abilities()
    };
    let one = (FAULT.0, FAULT.0);
    let events = chain(one);
    let (before, lost, later) = split(&events, one);
    let (feed, hands) = hand(silent.clone());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    for e in lost {
        hands.lose(e);
    }
    hands.all(later);
    settles(&router, &hands.node, 10);
    assert!(counter(&router, "dad_router_gaps_total{cause=\"parent_missing\"}") >= 1);
    router.stop();

    let chain = truth(&events);
    let router = played(
        "withheld",
        silent,
        &events,
        200,
        Script::new().with(Fault::Withhold {
            first: one.0,
            last: one.1,
            notice: false,
        }),
    );
    settles(&router, &chain, 10);
    assert!(counter(&router, "dad_router_gaps_total{cause=\"parent_missing\"}") >= 1);
    router.stop();
}

/// The slot said dead, and the bytes it wrote of the pool 0.
const DEAD: u64 = FIRST + 5;
const FORKED: u64 = 9_999;

/// The chain of a slot dead after its writes: the pool 0 written at
/// [`DEAD`] with [`FORKED`], the slot processed, then said dead; the next
/// slot's parent the one before it. The node holds the pool 0 as the
/// chain has it, of the slot after.
fn dead_chain() -> (Vec<Event>, Read) {
    let mut events = genesis();
    events.extend(slots(FIRST + 1, DEAD - 1, after));
    events.push(write(pool(0), &curve(0, FORKED), DEAD));
    events.push(transaction(DEAD, &[pool(0)]));
    events.push(slot(DEAD, Some(DEAD - 1), SlotStatus::Processed));
    let canonical = Read {
        key: pool(0),
        slot: DEAD + 1,
        account: Some(curve(0, DEAD + 1)),
    };
    events.push(slot(DEAD, None, SlotStatus::Dead));
    events.extend(slot_of(DEAD + 1, DEAD - 1, &[4]));
    events.extend(slots(DEAD + 2, DEAD + 20, after));
    (events, canonical)
}

/// **A slot dead after its writes**: what it wrote is read again, the
/// chain's bytes replacing the dead fork's. Red without the reads: the
/// pool keeps the dead slot's bytes.
#[test]
fn a_slot_dead_after_its_writes_is_read_again() {
    let (events, canonical) = dead_chain();
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    for e in &events {
        if matches!(e, Event::Slot(s) if s.status == SlotStatus::Dead) {
            hands.lose(write(
                canonical.key,
                canonical.account.as_ref().expect("held"),
                canonical.slot,
            ));
        }
        hands.chain(e.clone());
    }
    settles(&router, &hands.node, 10);
    assert_eq!(held(&router, 0).map(|(v, _)| v), Some(DEAD + 1));
    router.stop();

    let dead_at = events
        .iter()
        .position(|e| matches!(e, Event::Slot(s) if s.status == SlotStatus::Dead))
        .expect("a dead slot");
    let mut seeds = BTreeMap::new();
    seeds.insert(dead_at, canonical.clone());
    let rec = recording("dead", abilities(), &events, 200, &seeds);
    let (feed, reader) = Replay::new(rec)
        .pace(Pace::Recorded {
            speed: NonZeroU32::MIN,
        })
        .start();
    let router = start(Box::new(feed), Arc::new(reader), settings());
    let mut chain_events = events;
    chain_events.push(write(
        canonical.key,
        canonical.account.as_ref().expect("held"),
        canonical.slot,
    ));
    settles(&router, &truth(&chain_events), 10);
    assert_eq!(held(&router, 0).map(|(v, _)| v), Some(DEAD + 1));
    router.stop();
}

/// **A drop on a provider that replays**: the next session replays from
/// before the drop, and so there is no hole and nothing is read again.
/// Red where a replay is not believed: the drop is a hole, and the node
/// is asked for the pools.
#[test]
fn a_drop_on_a_provider_that_replays_is_no_hole() {
    let replays = Abilities {
        from_slot: Some(100),
        ..abilities()
    };
    let events = chain(FAULT);
    let (before, lost, later) = split(&events, FAULT);
    let replayed: Vec<Event> = split(&events, (FAULT.0 - 5, FAULT.0 - 1)).1;
    let (feed, hands) = hand(replays.clone());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    settles(&router, &hands.node, 10);
    let asked = |node: &Node| {
        let pools = pools();
        node.asked().iter().filter(|k| pools.contains(k)).count()
    };
    let before_drop = asked(&hands.node);
    hands.say(Event::Closed(Why::Broken));
    hands.say(opened(2, Some(FAULT.0 - 5)));
    for e in replayed.iter().chain(&lost).chain(&later) {
        hands.chain(e.clone());
    }
    settles(&router, &hands.node, 10);
    assert_eq!(asked(&hands.node), before_drop, "no pool read again");
    assert_eq!(
        counter(&router, "dad_router_gaps_total{cause=\"detached\"}"),
        0
    );
    router.stop();

    // Played: the recording holds the drop and the session that replays.
    let mut recorded: Vec<Event> = split(&events, FAULT).0;
    recorded.push(Event::Closed(Why::Broken));
    recorded.push(opened(2, Some(FAULT.0 - 5)));
    recorded.extend(replayed.iter().chain(&lost).chain(&later).cloned());
    let router = played("replays", replays, &recorded, 200, Script::new());
    settles(&router, &truth(&recorded), 10);
    assert_eq!(
        counter(&router, "dad_router_gaps_total{cause=\"detached\"}"),
        0
    );
    assert_eq!(counter(&router, "dad_router_repair_reads_total"), 0);
    router.stop();
}

/// **A task that holds the writer** for a while on the write of the
/// account `on.0` at the slot `on.1`, and on no other.
struct Holding {
    on: (Address, u64),
    time: Duration,
    held: Arc<std::sync::atomic::AtomicBool>,
}

impl Task for Holding {
    fn written(
        &self,
        _w: &mut dad_ingest::Writer<'_>,
        _put: &dad_store::Put,
        write: &AccountWrite,
    ) {
        if (write.key, write.slot) == self.on
            && !self.held.swap(true, std::sync::atomic::Ordering::AcqRel)
        {
            std::thread::sleep(self.time);
        }
    }
}

/// **The queue stays full**: the writer held 3 s, the feed pushes more
/// than the queue holds; after 2 s full the queue cuts, with a hole the
/// writer repairs once it goes on. Red without the repairs: the pools
/// written while it cut keep their old bytes. (On a made-up feed alone:
/// the queue is the router's, whatever the feed; a recording of the 64 MiB
/// it takes to fill it adds nothing.)
#[test]
fn a_queue_full_for_2_s_cuts_with_a_hole_repaired() {
    let events = chain(FAULT);
    let (before, lost, later) = split(&events, FAULT);
    let (feed, hands) = hand(abilities());
    // The write the writer holds on: the pool 7 at the slot before the
    // fault, which no slot of the chain writes.
    let on = (pool(7), FAULT.0 - 1);
    assert!(!events
        .iter()
        .any(|e| matches!(e, Event::Account(w) if (w.key, w.slot) == on)));
    let held = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let router = begin(
        kit(),
        settings(),
        vec![Box::new(feed)],
        hands.node.clone(),
        None,
        Extras::default(),
        Inside {
            times: SHORT,
            tasks: vec![Box::new(Holding {
                on,
                time: Duration::from_secs(3),
                held: held.clone(),
            })],
            ..Inside::default()
        },
    )
    .expect("starts");
    hands.all(before);
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    // The writer holds on that write; 80 MiB of an account no venue
    // claims fill the queue meanwhile.
    hands.chain(write(on.0, &curve(7, on.1), on.1));
    let big = Account {
        data: vec![0u8; 1 << 20].into(),
        owner: Address::new_from_array([0x77; 32]),
        lamports: 1,
    };
    for i in 0..80u8 {
        hands.chain(write(Address::new_from_array([i; 32]), &big, FAULT.0 - 1));
    }
    hands.all(lost);
    std::thread::sleep(Duration::from_millis(3_500));
    hands.all(later);
    settles(&router, &hands.node, 15);
    assert!(
        held.load(std::sync::atomic::Ordering::Acquire),
        "the writer was held"
    );
    assert!(counter(&router, "dad_router_gaps_total{cause=\"overflow\"}") >= 1);
    router.stop();
}

/// **Only a slot keeps a feed from silent**: a feed that pushes accounts
/// and a session's words every 10 ms, and no slot, for 1.2 s is red
/// `feed_silent` from 600 ms while it pushes, as one that pushes nothing is (a provider's pings and
/// writes say nothing of the chain's progress), and green at its next
/// slot. Red where any event counts as a slot.
#[test]
fn only_a_slot_keeps_a_feed_from_silent() {
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(genesis());
    hands.all(slots(FIRST + 1, FIRST + 5, after));
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    let busy = Instant::now();
    let mut n = 0;
    let mut red = false;
    while busy.elapsed() < Duration::from_millis(1_200) {
        hands.chain(write(pool(1), &curve(1, 10_000 + n), FIRST + 5));
        if n == 20 {
            hands.say(Event::Closed(Why::Ended));
            hands.say(opened(2, None));
        }
        n += 1;
        red |= says(&router, Code::FeedSilent);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        red,
        "green while the feed pushed no slot: {:?}",
        router.ready()
    );
    hands.all(slots(FIRST + 6, FIRST + 10, after));
    assert!(within(2, || !says(&router, Code::FeedSilent)));
    router.stop();
}

/// **A feed stated to stream transactions that streams none is warned
/// of, on what the feed pushed and on nothing else.** A full profile
/// with `feed.transactions = true`; the warning's time is 0.6 s here.
/// The node's reads of a venue's accounts, landed by the writer for
/// longer than that while the feed is quiet, warn of nothing: a read
/// comes with no transaction on any feed. The feed then pushes a
/// venue's accounts for longer than that with no transaction, and
/// readiness warns `transactions_unseen` with the count; a transaction
/// ends the warning, and one more account does not bring it back.
#[test]
fn a_feed_stated_to_stream_transactions_is_warned_of_on_what_it_pushed() {
    let (feed, hands) = hand(abilities());
    let mut stated = settings();
    stated.feed.transactions = Some(true);
    let router = start(Box::new(feed), hands.node.clone(), stated);
    let warned = |router: &Router| {
        let ready = router.ready();
        let said = ready
            .warnings
            .iter()
            .find(|w| w.code == dad_api::Warning::TransactionsUnseen);
        said.map(|w| w.detail.clone())
    };
    hands.all(genesis());
    assert!(within(10, || held(&router, 0).is_some()), "nothing held");
    // The node's reads, for a second: landed, and no warning.
    for round in 1..=10u64 {
        let read = Read {
            key: pool(0),
            slot: FIRST + round,
            account: Some(curve(0, 500 + round)),
        };
        router.post_reads(vec![read]);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(warned(&router), None, "warned of the node's reads");
    }
    let landed = within(10, || held(&router, 0) == Some((510, FIRST + 10)));
    assert!(landed, "{:?}", held(&router, 0));
    assert_eq!(warned(&router), None, "warned of the node's reads");
    // The feed's accounts, a round every 100 ms and no transaction, for a
    // second and until warned: a router kept off its cores may see a
    // second of them in less than its 0.6 s. Counted once each has
    // landed: every one the feed pushed.
    let mut round = 0u64;
    while round < 10 || warned(&router).is_none() {
        round += 1;
        assert!(round <= 600, "never warned");
        let slot = FIRST + 20 + round;
        hands.chain(write(pool(1), &curve(1, slot), slot));
        hands.chain(write(CLOCK_SYSVAR, &clock(slot), slot));
        hands.chain(super::slot(slot, Some(slot - 1), SlotStatus::Processed));
        std::thread::sleep(Duration::from_millis(100));
    }
    let last = FIRST + 20 + round;
    let landed = within(AT_LAST.as_secs(), || held(&router, 1) == Some((last, last)));
    assert!(landed, "{:?}", held(&router, 1));
    let count = format!("the feed pushed {round} accounts");
    let counted = within(AT_LAST.as_secs(), || {
        warned(&router).is_some_and(|said| said.starts_with(&count))
    });
    assert!(counted, "{:?}, {round} pushed", warned(&router));
    // A transaction: the feed streams them.
    let after = last + 1;
    hands.chain(transaction(after, &[pool(1)]));
    let ended = within(AT_LAST.as_secs(), || warned(&router).is_none());
    assert!(ended, "still warned");
    // One account more, landed, does not bring it back.
    hands.chain(write(pool(1), &curve(1, 77), after + 1));
    let landed = within(AT_LAST.as_secs(), || {
        held(&router, 1) == Some((77, after + 1))
    });
    assert!(landed, "{:?}", held(&router, 1));
    assert_eq!(warned(&router), None, "one account is not a feed with none");
    router.stop();
}

/// **An account the queue refuses and the feed pushes again is counted
/// once.** A full profile with `feed.transactions = true`, and a sink of
/// the router's on a queue that nothing drains and that holds one event:
/// an account of a venue's program taken, then, the warning's time
/// later, another refused five times as the feed pushes it again.
/// Readiness warns `transactions_unseen` of the two accounts the feed
/// pushed, not of each push. Red where each push is counted.
#[test]
fn an_account_the_queue_refuses_and_the_feed_pushes_again_is_counted_once() {
    use dad_source::{Pushed, Sink};
    let (feed, hands) = hand(abilities());
    let mut stated = settings();
    stated.feed.transactions = Some(true);
    let router = start(Box::new(feed), hands.node, stated);
    let (_queue, held) = dad_ingest::queue(1);
    let mut sink = crate::threads::FeedSink {
        queue: Arc::new(std::sync::Mutex::new(held)),
        warm: router.ctx.warm.clone(),
        ctx: router.ctx.clone(),
        refused: false,
    };
    let taken = sink.push(write(pool(1), &curve(1, 1), FIRST));
    assert_eq!(taken, Pushed::Taken);
    std::thread::sleep(SHORT.unseen);
    let mut again = write(pool(2), &curve(2, 2), FIRST + 1);
    for _ in 0..5 {
        match sink.push(again) {
            Pushed::Full(back) => again = back,
            Pushed::Taken => panic!("a queue that holds one event took two"),
        }
    }
    let warned = || {
        let ready = router.ready();
        let said = ready
            .warnings
            .iter()
            .find(|w| w.code == dad_api::Warning::TransactionsUnseen);
        said.map(|w| w.detail.clone())
    };
    assert!(
        within(AT_LAST.as_secs(), || warned().is_some()),
        "never warned"
    );
    let said = warned().expect("warned");
    assert!(said.starts_with("the feed pushed 2 accounts"), "{said}");
    router.stop();
}

/// **Under the light profile no trade is measured against a stopped
/// pool's state that is behind the gate.** A chosen coin's curve trades,
/// then completes: the index keeps the state it last priced on, by its
/// pair, for the guard to measure a trade of the pair against. The feed
/// here says nothing of what it subscribed, so no key is followed: the
/// profile's view gives that state while it is within eight slots of
/// the head, and none once it is older, where the index still holds it.
#[test]
fn a_stopped_pools_last_state_behind_the_gate_is_no_reference() {
    use dad_search::market::Market;
    let (feed, hands) = hand(abilities());
    let text = format!("[profile]\nkind = light\nmints = {}", coin(0));
    let mut light = Settings::read(&text, Vec::<(String, String)>::new()).expect("settings");
    light.snapshot.every_s = 0;
    light.swap = settings().swap;
    let router = start(Box::new(feed), hands.node.clone(), light);
    // The two mints, which the node holds and no venue's feed writes.
    let mint = |decimals| dad_testkit::accounts::Mint::spl(decimals).account();
    hands.lose(write(coin(0), &mint(6), FIRST));
    hands.lose(write(dad_token::address::WRAPPED_SOL_MINT, &mint(9), FIRST));
    hands.all(genesis());
    let ctx = &router.ctx;
    let index = &*ctx.index;
    let complete = CurveSpec {
        coin: coin(0),
        state: CurveState {
            real_quote: FIRST,
            complete: true,
            ..CurveState::LAUNCH
        },
    };
    assert!(within(10, || index.mint(&coin(0)).is_some()), "not held");
    hands.chain(write(pool(0), &complete.account(), FIRST + 1));
    hands.all(slots(FIRST + 1, FIRST + 1, |_| Vec::new()));
    // The pair, by the hub the stopped state is kept against.
    let kept = |index: &crate::Index| {
        let coin = index.mint(&coin(0))?;
        let hubs = index.hubs().iter();
        hubs.map(|hub| (coin, *hub))
            .find(|(coin, hub)| index.stopped(*coin, *hub).is_some())
    };
    assert!(within(10, || kept(index).is_some()), "no state kept");
    let (a, b) = kept(index).expect("kept");
    let view = || ctx.tasks.profile.view(ctx).expect("a light profile");
    assert!(view().stopped(a, b).is_some(), "within 8 slots");
    hands.all(slots(FIRST + 2, FIRST + 20, |_| Vec::new()));
    assert!(within(10, || ctx.store.head() == FIRST + 20));
    assert!(within(10, || view().stopped(a, b).is_none()));
    assert!(index.stopped(a, b).is_some(), "the index holds it still");
    router.stop();
}

/// Runs `f` to its end on this thread.
pub(super) fn block_on<F: std::future::Future>(f: F) -> F::Output {
    use std::task::{Context, Poll, Wake, Waker};
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut f = std::pin::pin!(f);
    loop {
        if let Poll::Ready(out) = f.as_mut().poll(&mut cx) {
            return out;
        }
        std::thread::park_timeout(Duration::from_millis(20));
    }
}

/// **A quote while a cut in the stream is repaired reads the pools behind
/// the gate its search meets, or is refused**: two pools of a coin against
/// SOL, the one that pays more written last before the cut (its coin's
/// vault again in the cut, which the feed never brings), the other written
/// again after it. While the repair runs (the node fails every call of the
/// background lane and every block), the first is behind the gate. With
/// the node failing every call, the quote is refused, never answered on
/// the other pool alone; once the node answers, the quote reads the first
/// pool on the request's own lane and is answered on it, as the node holds
/// it. Red without the reads: answered on the pool that pays 5% less.
#[test]
fn a_quote_during_a_repair_reads_the_pools_behind_the_gate_or_is_refused() {
    use dad_search::market::Status;
    use dad_search::route::{Ask, NoAnswer, VenueSet};
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;
    use dad_token::address::WRAPPED_SOL_MINT as SOL;

    let coin = coin(9);
    // A SOL each; 2.1 coins a SOL, then 2, then 2.2 once the cut moved it.
    let more = VaultsSpec::canonical(coin, [2_100_000_000, 1_000_000_000]);
    let less = VaultsSpec::new(
        Address::new_from_array([0x62; 32]),
        coin,
        SOL,
        [2_000_000_000, 1_000_000_000],
    );
    let moved = VaultsSpec::canonical(coin, [2_200_000_000, 1_000_000_000]);
    // A pool's accounts, its own first: the store admits a vault once a
    // pool wants it.
    let written = |spec: &VaultsSpec, slot: u64| -> Vec<Event> {
        let mut chain = Chain::new();
        spec.put(&mut chain);
        let mut accounts: Vec<_> = chain.iter().map(|(k, a)| (*k, a.clone())).collect();
        accounts.sort_by_key(|(k, _)| *k != spec.key);
        accounts.iter().map(|(k, a)| write(*k, a, slot)).collect()
    };
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    let mut before = genesis();
    before.extend(written(&more, FIRST));
    before.extend(written(&less, FIRST));
    before.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
    hands.all(before);
    let trades = |r: &Router| {
        let pools = r.index().census().pools;
        [more.key, less.key].iter().all(|key| {
            pools
                .iter()
                .any(|p| p.key == *key && p.status == Status::Trades)
        })
    };
    assert!(within(60, || trades(&router)), "both pools trade");
    settles(&router, &hands.node, 30);

    // The cut: ten slots the feed never brings, the coin's vault of the
    // pool that pays more written in them; then the second session.
    hands.node.fail_background(true);
    hands.say(Event::Closed(Why::Ended));
    let vault = more.state.base_vault;
    let in_cut = written(&moved, FIRST + 12)
        .into_iter()
        .filter(|e| matches!(e, Event::Account(w) if w.key == vault));
    for e in in_cut.chain(slots(FIRST + 11, FIRST + 20, |_| Vec::new())) {
        hands.lose(e);
    }
    hands.say(opened(2, None));
    let mut after = written(&less, FIRST + 21);
    after.extend(slots(FIRST + 21, FIRST + 30, |_| Vec::new()));
    hands.all(after);
    let repairing = |r: &Router| {
        let fresh = matches!(r.store().get(&less.state.base_vault), Got::Present(_, s, _) if s > FIRST + 20);
        fresh && r.store().coverage().repairing()
    };
    assert!(within(60, || repairing(&router)), "the repair runs");
    let gated = |r: &Router| {
        let pools = r.index().census().pools;
        pools
            .iter()
            .any(|p| p.key == more.key && p.status == Status::Gated)
    };
    assert!(
        within(60, || gated(&router)),
        "the pool that pays more is behind the gate"
    );

    let ask = Ask {
        input: SOL,
        output: coin,
        amount: 1_000_000,
        mode: dad_venue::Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 3,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: dad_search::guard::Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    // The node down: refused, not answered on the pool that pays less.
    hands.node.fail_next(u32::MAX);
    let refused = block_on(router.quote_cold(&ask));
    assert!(
        matches!(refused, Err(NoAnswer::RereadUnanswered)),
        "{refused:?}"
    );
    // The node back: the pool behind the gate read, and quoted as it is.
    hands.node.fail_next(0);
    let answer = block_on(router.quote_cold(&ask)).expect("answered");
    let step = answer.routes[0].steps[0];
    assert_eq!(step.pool, more.key, "{answer:?}");
    // 2.2 coins a SOL less the fee: more than 2.1 pays.
    assert!(answer.amount_out > 2_150_000, "{answer:?}");
    assert!(
        router.store().coverage().repairing(),
        "the repair still runs"
    );
    router.stop();
}

/// What a thousandth of a SOL pays in `coin`; `None` where it is refused.
fn asks(router: &Router, coin: Address) -> Option<u64> {
    let ask = dad_search::route::Ask {
        input: dad_token::address::WRAPPED_SOL_MINT,
        output: coin,
        amount: 1_000_000,
        mode: dad_venue::Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 3,
        venues: dad_search::route::VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: dad_search::guard::Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    let answer = block_on(router.quote_cold(&ask));
    answer.ok().map(|answer| answer.amount_out)
}

/// **Holes in a row**: a router of four coins' pools, and a feed that says
/// one hole after another, ten slots each, the node a slot short of each
/// hole's end until it is let go on.
struct Row {
    router: Router,
    hands: super::node::Hands,
    pools: Vec<dad_testkit::vaults::VaultsSpec>,
    at: u64,
    withheld: Vec<Event>,
    /// Whether the feed says the slots past a hole confirmed: until one is,
    /// the repair asks for none of the hole's blocks.
    confirms: bool,
}

impl Row {
    fn new() -> Row {
        Row::of_pools(Row::four(), abilities())
    }

    /// A pool of each of four coins.
    fn four() -> Vec<dad_testkit::vaults::VaultsSpec> {
        use dad_testkit::vaults::VaultsSpec;
        (9..13)
            .map(|n| VaultsSpec::canonical(coin(n), [2_000_000_000, 1_000_000_000]))
            .collect()
    }

    fn of_pools(pools: Vec<dad_testkit::vaults::VaultsSpec>, abilities: Abilities) -> Row {
        let (feed, hands) = hand(abilities);
        let router = start(Box::new(feed), hands.node.clone(), settings());
        let mut before = genesis();
        for spec in &pools {
            before.extend(Row::written(spec, FIRST));
        }
        before.extend(slots(FIRST + 1, FIRST + 10, |_| Vec::new()));
        hands.all(before);
        let mut row = Row {
            router,
            hands,
            pools,
            at: FIRST + 10,
            withheld: Vec::new(),
            confirms: true,
        };
        assert!(within(60, || row.gated() == 0 && row.served() == row.pools.len()));
        settles(&row.router, &row.hands.node, 30);
        let ready = row.goes_on_until(|row| row.router.ready().ready());
        assert!(ready, "{:?}", row.router.ready());
        row
    }

    /// The feed and the node go on, a slot at a time, until `done`, a minute
    /// at most: a feed that says nothing meanwhile would be a red of its own.
    fn goes_on_until(&mut self, done: impl Fn(&Row) -> bool) -> bool {
        within(60, || {
            if done(self) {
                return true;
            }
            self.at += 1;
            self.hands.all(slots(self.at, self.at, |_| Vec::new()));
            std::thread::sleep(Duration::from_millis(20));
            false
        })
    }

    /// The pool's accounts written at `slot`, its own first.
    fn written(spec: &dad_testkit::vaults::VaultsSpec, slot: u64) -> Vec<Event> {
        let mut chain = dad_testkit::accounts::Chain::new();
        spec.put(&mut chain);
        let mut accounts: Vec<_> = chain.iter().map(|(k, a)| (*k, a.clone())).collect();
        accounts.sort_by_key(|(k, _)| *k != spec.key);
        accounts.iter().map(|(k, a)| write(*k, a, slot)).collect()
    }

    fn of(&self, status: dad_search::market::Status) -> usize {
        let held = self.router.index().census().pools;
        let of = |p: &&dad_testkit::vaults::VaultsSpec| {
            held.iter().any(|x| x.key == p.key && x.status == status)
        };
        self.pools.iter().filter(of).count()
    }

    fn gated(&self) -> usize {
        self.of(dad_search::market::Status::Gated)
    }

    fn served(&self) -> usize {
        self.of(dad_search::market::Status::Trades)
    }

    /// The next hole, and the slots after it; the feed writes `fed` again
    /// past its end.
    fn hole(&mut self, fed: &[usize]) {
        let at = self.at;
        self.withheld.extend(slots(at + 1, at + 5, |_| Vec::new()));
        self.hands.say(Event::Gap(Gap {
            last: at,
            resume: at + 6,
            cause: GapCause::Announced,
        }));
        let mut later = Vec::new();
        for n in fed {
            later.extend(Row::written(&self.pools[*n], at + 6));
        }
        later.extend(slots(at + 6, at + 10, |_| Vec::new()));
        if !self.confirms {
            later.retain(|e| !matches!(e, Event::Slot(s) if s.status == SlotStatus::Confirmed));
        }
        for e in later {
            self.withheld.push(e.clone());
            self.hands.say(e);
        }
        self.at += 10;
        let all = self.pools.len() - fed.len();
        assert!(within(10, || self.gated() == all), "{} gated", self.gated());
    }

    /// The node goes on to where the feed is.
    fn node_goes_on(&mut self) {
        for e in self.withheld.drain(..) {
            self.hands.node.apply(&e);
        }
    }
}

/// **Holes one after another, none repaired before the next**: every pool
/// stays behind the gate and every quote is refused, so the router is not
/// ready, `store_unread` and 503, and no sooner than the time it takes; and
/// it is ready as soon as the node is past the last hole's end, every coin
/// quoted again. Red without it: ready, and every quote refused.
#[test]
fn holes_in_a_row_that_refuse_every_quote_are_red_until_repaired() {
    let mut row = Row::new();
    let began = Instant::now();
    let mut holes = 0;
    while !says(&row.router, Code::StoreUnread) {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "ready after {holes} holes, every quote refused"
        );
        row.hole(&[]);
        holes += 1;
        for spec in &row.pools {
            let refused = asks(&row.router, spec.state.base);
            assert!(refused.is_none(), "{refused:?}");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(holes > 1);
    assert!(began.elapsed() >= SHORT.blocked, "{:?}", began.elapsed());
    assert_eq!(row.router.ready().status(), 503);
    // Another hole: still red.
    row.hole(&[]);
    assert!(says(&row.router, Code::StoreUnread));

    row.node_goes_on();
    assert!(
        within(10, || row.router.ready().ready()),
        "{:?}",
        row.router.ready()
    );
    assert_eq!(row.router.ready().status(), 200);
    assert!(within(10, || row.pools.iter().all(|p| asks(
        &row.router,
        p.state.base
    )
    .is_some())));
    // The requests lift the gate of what they read before the repair is done.
    assert!(within(10, || !row.router.store().coverage().repairing()));
    row.router.stop();
}

/// Never `store_unread`, however long the holes go on past [`SHORT`]'s
/// time: `each` plays one.
fn stays_ready(row: &mut Row, mut each: impl FnMut(&mut Row)) {
    let began = Instant::now();
    while began.elapsed() < SHORT.blocked * 3 {
        each(row);
        assert!(!said_within(
            &row.router,
            Code::StoreUnread,
            Duration::from_millis(100)
        ));
    }
}

/// **One hole soon repaired is not red**: every pool behind the gate, then
/// quoted again, and `store_unread` at no look.
#[test]
fn one_hole_soon_repaired_leaves_the_router_ready() {
    let mut row = Row::new();
    row.hole(&[]);
    row.node_goes_on();
    assert!(!said_within(
        &row.router,
        Code::StoreUnread,
        SHORT.blocked * 2
    ));
    assert!(row
        .pools
        .iter()
        .all(|p| asks(&row.router, p.state.base).is_some()));
    row.router.stop();
}

/// **Holes in a row each repaired before the next are not red**, however
/// many: what each takes does not add up.
#[test]
fn holes_in_a_row_each_repaired_leave_the_router_ready() {
    let mut row = Row::new();
    stays_ready(&mut row, |row| {
        row.hole(&[]);
        row.node_goes_on();
        assert!(within(10, || row.gated() == 0));
    });
    row.router.stop();
}

/// **Holes in a row never repaired, with a pool served, are not red** while
/// the repair is by their blocks: the feed writes one pool past each hole,
/// and it is quoted; the three others are refused, by a repair that is never
/// done, for it waits for a slot past the hole to be confirmed.
#[test]
fn holes_in_a_row_that_leave_a_pool_served_are_not_red() {
    let mut row = Row::new();
    row.confirms = false;
    stays_ready(&mut row, |row| {
        row.hole(&[0]);
        assert!(within(10, || asks(&row.router, row.pools[0].state.base).is_some()));
        assert!(asks(&row.router, row.pools[1].state.base).is_none());
    });
    assert!(row.router.store().coverage().repairing());
    let given_up = counter(&row.router, "dad_router_repair_blocks_given_up_total");
    assert_eq!(given_up, 0, "still by blocks");
    row.router.stop();
}

/// **The same where the node does not give the blocks**: everything is read
/// again, and it takes half of the pools served.
#[test]
fn holes_in_a_row_that_leave_half_the_pools_served_are_not_red() {
    let mut row = Row::new();
    stays_ready(&mut row, |row| {
        row.hole(&[0, 1]);
        for n in [0, 1] {
            assert!(within(10, || asks(&row.router, row.pools[n].state.base).is_some()));
        }
        assert!(asks(&row.router, row.pools[2].state.base).is_none());
    });
    assert!(row.router.store().coverage().repairing());
    let given_up = counter(&row.router, "dad_router_repair_blocks_given_up_total");
    assert!(given_up >= 1, "read again");
    row.router.stop();
}

/// **A repair that reads everything again is red while it keeps most pools
/// behind the gate**, though the node is past the hole's end: a coin of more
/// pools than a request reads is refused all the while. Not before the time
/// it takes, and no more once half of the pools are served, the repair still
/// on. Red without it: ready, and every quote refused.
#[test]
fn a_long_reread_that_keeps_most_pools_behind_is_red_until_half_are_served() {
    use dad_testkit::vaults::VaultsSpec;
    use dad_token::address::WRAPPED_SOL_MINT;
    // A request that is refused has read 64 of them, and those are served.
    let many = 200u8;
    let pools = (0..many)
        .map(|n| {
            let mut key = [0x62; 32];
            key[0] = n;
            let key = Address::new_from_array(key);
            let reserves = [2_000_000_000, 1_000_000_000];
            VaultsSpec::new(key, coin(9), WRAPPED_SOL_MINT, reserves)
        })
        .collect();
    let no_blocks = Abilities {
        blocks: false,
        ..abilities()
    };
    let mut row = Row::of_pools(pools, no_blocks);
    assert!(asks(&row.router, coin(9)).is_some());
    // The repair's reads fail, as those of one that lasts; a request's do not.
    row.hands.node.fail_background(true);
    let began = Instant::now();
    row.hole(&[]);
    row.node_goes_on();
    assert_eq!(asks(&row.router, coin(9)), None);
    let red = |row: &Row| says(&row.router, Code::StoreUnread);
    assert!(row.goes_on_until(red), "ready, every quote refused");
    // The first look counts the time since the one before the hole.
    let took = began.elapsed() + crate::ready::EVERY;
    assert!(took >= SHORT.blocked, "{took:?}");
    assert_eq!(row.router.ready().status(), 503);

    // The feed writes half of them: served, with the repair not done.
    assert!(
        row.served() * 2 < row.pools.len(),
        "{} served",
        row.served()
    );
    for n in 0..usize::from(many / 2) {
        row.hands.all(Row::written(&row.pools[n], row.at));
    }
    let ready = row.goes_on_until(|row| row.router.ready().ready());
    assert!(ready, "{:?}", row.router.ready());
    assert!(row.router.store().coverage().repairing());
    row.hands.node.fail_background(false);
    assert!(row.goes_on_until(|row| row.gated() == 0));
    assert!(within(10, || asks(&row.router, coin(9)).is_some()));
    row.router.stop();
}

/// **The same while the pools between the hubs are not read**: most of the
/// pools are served, and a quote of wrapped SOL for USDC still meets one
/// behind the gate, its read not answered: red, until that one is served,
/// the repair still on. Red without it: ready with three pools of four
/// served, and the quote refused.
#[test]
fn a_long_reread_is_red_until_the_hubs_are_quoted() {
    use dad_testkit::vaults::VaultsSpec;
    use dad_token::address::WRAPPED_SOL_MINT;
    let usdc = Settings::default().route.hubs[1];
    let hubs = VaultsSpec::new(
        Address::new_from_array([0x63; 32]),
        WRAPPED_SOL_MINT,
        usdc,
        [2_000_000_000, 1_000_000_000],
    );
    let mut pools = vec![hubs];
    pools.extend(Row::four().into_iter().take(3));
    let no_blocks = Abilities {
        blocks: false,
        ..abilities()
    };
    let mut row = Row::of_pools(pools, no_blocks);
    assert!(asks(&row.router, usdc).is_some());
    row.hands.node.fail_background(true);
    row.hole(&[]);
    row.node_goes_on();
    let red = |row: &Row| says(&row.router, Code::StoreUnread);
    assert!(row.goes_on_until(red), "ready, every pool behind the gate");

    // The feed writes the three coins' pools: most are served.
    for n in 1..4 {
        row.hands.all(Row::written(&row.pools[n], row.at));
    }
    assert!(row.goes_on_until(|row| row.served() == 3));
    let began = Instant::now();
    row.goes_on_until(|row| !red(row) || began.elapsed() > SHORT.blocked * 2);
    assert!(red(&row), "ready, and wrapped SOL is not quoted for USDC");

    // The hubs' own pool written: ready, the repair not done.
    row.hands.all(Row::written(&row.pools[0], row.at));
    assert!(row.goes_on_until(|row| row.router.ready().ready()));
    assert!(row.router.store().coverage().repairing());
    assert!(asks(&row.router, usdc).is_some());
    row.router.stop();
}

/// **A hole repaired by its blocks is not red for the hubs' pool**, behind
/// the gate longer than the time it takes: the repair reads what the hole
/// wrote, and the next slots bring it.
#[test]
fn a_hole_repaired_by_blocks_that_gates_the_hubs_is_not_red() {
    use dad_testkit::vaults::VaultsSpec;
    use dad_token::address::WRAPPED_SOL_MINT;
    let usdc = Settings::default().route.hubs[1];
    let reserves = [2_000_000_000, 1_000_000_000];
    let key = Address::new_from_array([0x63; 32]);
    let hubs = VaultsSpec::new(key, WRAPPED_SOL_MINT, usdc, reserves);
    let mut pools = Row::four();
    pools.push(hubs);
    let mut row = Row::of_pools(pools, abilities());
    row.confirms = false;
    stays_ready(&mut row, |row| row.hole(&[0, 1, 2, 3]));
    assert!(row.router.store().coverage().repairing());
    row.router.stop();
}

/// **A short one is not**: everything read again at once, every pool served
/// again before the time is over.
#[test]
fn a_reread_soon_done_leaves_the_router_ready() {
    let no_blocks = Abilities {
        blocks: false,
        ..abilities()
    };
    let mut row = Row::of_pools(Row::four(), no_blocks);
    stays_ready(&mut row, |row| {
        row.hole(&[]);
        row.node_goes_on();
        assert!(within(10, || row.gated() == 0));
    });
    row.router.stop();
}
