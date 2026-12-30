//! **Faults of the feed's inputs**: a subscription refused, a `Rent` the
//! router may not pay on, a clock that stops; and the clock asked of the
//! node only while the feed's copy is behind.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::Duration;

use dad_api::Code;
use dad_source::{Event, FeedError, Why};
use dad_source_replay::{Pace, Replay};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};

use super::node::hand;
use super::*;

/// **The subscription refused**: refused once and taken narrowed, the
/// feed follows and nothing is red; refused again, the feed stops and
/// readiness is red `feed_refused`, and stays so. (A played provider is
/// never refused.) Red without the rule: the refused feed reads green
/// once its first slots came.
#[test]
fn a_subscription_refused_after_one_narrowing_is_red_and_once_is_not() {
    // Refused once, then taken narrowed.
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.say(opened(1, None));
    hands.say(Event::Closed(Why::Refused));
    let mut events = genesis();
    events[0] = opened(2, None);
    hands.all(events);
    hands.all(slots(FIRST + 1, FIRST + 5, |_| vec![0]));
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    router.stop();

    // Refused again: the feed stops.
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(genesis());
    hands.all(slots(FIRST + 1, FIRST + 5, |_| vec![0]));
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    hands.say(Event::Closed(Why::Refused));
    hands.say(opened(2, None));
    hands.say(Event::Closed(Why::Refused));
    hands.end(Err(FeedError::Refused(
        "the provider takes no such filter".into(),
    )));
    assert!(within(5, || says(&router, Code::FeedRefused)));
    std::thread::sleep(SHORT.silent);
    assert!(says(&router, Code::FeedRefused));
    let red = router.ready();
    let said = red.reds.iter().find(|r| r.code == Code::FeedRefused);
    assert_eq!(
        said.map(|r| r.detail.as_str()),
        Some("the provider takes no such filter")
    );
    let stopped = router.stop();
    assert!(matches!(
        stopped.feeds[..],
        [Some(Err(FeedError::Refused(_)))]
    ));
}

/// The chain of an absurd `Rent`: the genesis, ten slots, the rent at
/// 9,999 lamports a byte, ten slots, the rent right again, ten slots.
fn rent_chain() -> Vec<Event> {
    let mut events = genesis();
    events.extend(slots(FIRST + 1, FIRST + 10, |_| vec![1]));
    events.push(write(RENT_SYSVAR, &rent(9_999), FIRST + 11));
    events.extend(slots(FIRST + 11, FIRST + 20, |_| vec![1]));
    events.push(write(RENT_SYSVAR, &rent(3_480), FIRST + 21));
    events.extend(slots(FIRST + 21, FIRST + 30, |_| vec![1]));
    events
}

/// **`Rent` absurd**: a rate above the most mainnet has charged is red
/// `rent_unreadable`, saying why, until a right one comes: both ways, on
/// a made-up feed and a played one. Red without the rule: green
/// throughout.
#[test]
fn a_rent_above_the_ceiling_is_red_until_a_right_one() {
    let events = rent_chain();
    let at = events
        .iter()
        .position(
            |e| matches!(e, Event::Account(w) if w.key == RENT_SYSVAR && w.slot == FIRST + 11),
        )
        .expect("the absurd rent");
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(events[..at].iter().cloned());
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    hands.chain(events[at].clone());
    assert!(within(5, || says(&router, Code::RentUnreadable)));
    let red = router.ready();
    let said = red.reds.iter().find(|r| r.code == Code::RentUnreadable);
    assert!(
        said.is_some_and(|r| r.detail.contains("above the highest")),
        "{red:?}"
    );
    hands.all(events[at + 1..].iter().cloned());
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    router.stop();

    // Played, 20 ms an event: the absurd rent held for some 1.2 s.
    let rec = recording("rent", abilities(), &events, 20_000, &BTreeMap::new());
    let (feed, reader) = Replay::new(rec)
        .pace(Pace::Recorded {
            speed: NonZeroU32::MIN,
        })
        .start();
    let router = start(Box::new(feed), Arc::new(reader), settings());
    assert!(within(10, || says(&router, Code::RentUnreadable)
        && says_only_rent(&router)));
    assert!(
        within(10, || router.ready().ready()),
        "{:?}",
        router.ready()
    );
    router.stop();
}

/// Whether the only red is `rent_unreadable`: the store warm, the clock
/// held.
fn says_only_rent(router: &Router) -> bool {
    reds(&router.ready()) == [Code::RentUnreadable]
}

/// The chain of a clock that stops: the genesis, then `n` slots after
/// it, each writing the pool 1, with no clock.
fn clockless(from: u64, n: u64) -> Vec<Event> {
    slots(from, from + n - 1, |_| vec![1])
        .into_iter()
        .filter(|e| !matches!(e, Event::Account(w) if w.key == CLOCK_SYSVAR))
        .collect()
}

/// **The clock stops** on the feed: the node is asked for it, once every
/// while at most, and readiness stays green over 300 slots; when the node
/// is behind too, the clock held falls 256 slots behind the head and
/// readiness is red `clock_missing`, until a clock comes. Played: the
/// clock stops in the recording, and the node holds it as stopped. Red
/// without the rule: green throughout.
#[test]
fn a_clock_that_stops_is_read_from_the_node_and_red_when_the_node_lags_too() {
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(genesis());
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    // The feed loses the clock; the node has it.
    let mut s = FIRST + 1;
    for _ in 0..300 {
        for e in slot_of(s, s - 1, &[1]) {
            match &e {
                Event::Account(w) if w.key == CLOCK_SYSVAR => hands.lose(e),
                _ => hands.chain(e),
            }
        }
        s += 1;
        std::thread::sleep(Duration::from_micros(500));
    }
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    assert!(hands.node.asked_of(&CLOCK_SYSVAR) >= 2);
    // Now the node is behind too.
    hands.all(clockless(s, 300));
    s += 300;
    assert!(within(5, || says(&router, Code::ClockMissing)));
    hands.all(slot_of(s, s - 1, &[1]));
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    router.stop();

    let mut events = genesis();
    events.extend(clockless(FIRST + 1, 300));
    events.extend(slot_of(FIRST + 301, FIRST + 300, &[1]));
    let rec = recording("clock", abilities(), &events, 2_000, &BTreeMap::new());
    let (feed, reader) = Replay::new(rec)
        .pace(Pace::Recorded {
            speed: NonZeroU32::MIN,
        })
        .start();
    let router = start(Box::new(feed), Arc::new(reader), settings());
    assert!(within(10, || says(&router, Code::ClockMissing)));
    assert!(
        within(10, || router.ready().ready()),
        "{:?}",
        router.ready()
    );
    router.stop();
}

/// **The clock is asked of the node only while the feed's copy is more
/// than 8 slots behind the head**, once every while at most: with the
/// feed's clock at every slot, only for the node's slot, once each
/// [`SHORT`]`.late_ask`; with the feed's clock stopped, at most once each
/// [`SHORT`]`.clock_every`. Red where the clock is read every while
/// regardless.
#[test]
fn the_clock_is_asked_of_the_node_only_while_the_feeds_copy_is_behind() {
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(genesis());
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    std::thread::sleep(SHORT.clock_every * 3);
    let started = hands.node.asked_of(&CLOCK_SYSVAR);
    let mut s = FIRST + 1;
    let fresh = Instant::now();
    while fresh.elapsed() < Duration::from_millis(500) {
        hands.all(slot_of(s, s - 1, &[1]));
        s += 1;
        std::thread::sleep(Duration::from_millis(2));
    }
    let asked = hands.node.asked_of(&CLOCK_SYSVAR) - started;
    let most = (fresh.elapsed().as_millis() / SHORT.late_ask.as_millis()) as usize + 1;
    assert!(
        asked <= most,
        "the feed's clock is fresh: {asked} reads, {most} at most"
    );
    let started = hands.node.asked_of(&CLOCK_SYSVAR);
    // The feed's clock stops: asked, once a while at most.
    let behind = Instant::now();
    while behind.elapsed() < Duration::from_millis(500) {
        hands.all(clockless(s, 1));
        s += 1;
        std::thread::sleep(Duration::from_millis(2));
    }
    let asked = hands.node.asked_of(&CLOCK_SYSVAR) - started;
    let most = (behind.elapsed().as_millis() / SHORT.clock_every.as_millis()) as usize + 1;
    assert!((1..=most).contains(&asked), "{asked} reads, {most} at most");
    router.stop();
}

/// The made-up chain's slots `from..=to` writing the pool 1, with no
/// `Clock` and no `Rent` on the feed.
fn sysvarless(from: u64, to: u64) -> Vec<Event> {
    slots(from, to, |_| vec![1])
        .into_iter()
        .filter(
            |e| !matches!(e, Event::Account(w) if w.key == CLOCK_SYSVAR || w.key == RENT_SYSVAR),
        )
        .collect()
}

/// **The watched inputs are read from the node at the start**: a feed
/// that never writes `Rent` (mainnet hardly ever does, and a feed brings
/// an account only when it is written) and no `Clock` leaves a router
/// green through what it reads of the node alone; `Rent`, once held, is
/// not asked again. Played too: the recording's reads beside the feed
/// hold both. Red where the start's read is skipped: `rent_unreadable`
/// for good.
#[test]
fn the_watched_inputs_are_read_from_the_node_at_the_start() {
    let (feed, hands) = hand(abilities());
    hands.lose(write(RENT_SYSVAR, &rent(3_480), FIRST));
    hands.lose(write(CLOCK_SYSVAR, &clock(FIRST), FIRST));
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.say(opened(1, None));
    let mut s = FIRST;
    let green = within(5, || {
        hands.all(sysvarless(s, s));
        s += 1;
        // The start's repair reads what was read of its last slot again.
        router.ready().ready() && !router.store().coverage().repairing()
    });
    assert!(green, "{:?}", router.ready());
    let asked = hands.node.asked_of(&RENT_SYSVAR);
    assert!(asked >= 1);
    for _ in 0..50 {
        hands.all(sysvarless(s, s));
        s += 1;
        std::thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(
        hands.node.asked_of(&RENT_SYSVAR),
        asked,
        "Rent held: not asked again"
    );
    assert!(router.ready().ready(), "{:?}", router.ready());
    router.stop();

    // Played: the reads beside the feed hold both, the stream neither.
    let mut events = vec![opened(1, None)];
    events.extend(sysvarless(FIRST, FIRST + 60));
    let mut seeds = BTreeMap::new();
    for (at, (key, account)) in [(RENT_SYSVAR, rent(3_480)), (CLOCK_SYSVAR, clock(FIRST))]
        .into_iter()
        .enumerate()
    {
        seeds.insert(
            at,
            dad_source::Read {
                key,
                slot: FIRST,
                account: Some(account),
            },
        );
    }
    let rec = recording("watched-read", abilities(), &events, 20_000, &seeds);
    let (feed, reader) = Replay::new(rec)
        .pace(Pace::Recorded {
            speed: NonZeroU32::MIN,
        })
        .start();
    let router = start(Box::new(feed), Arc::new(reader), settings());
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    router.stop();
}

/// **The clock is asked again by the slot it states, not by its read's**:
/// a node that answers a clock of an old slot, however fresh its answer's
/// own slot, is asked again at each turn while the clock it gives is more
/// than 8 slots behind (here at least twenty times in a second, a turn
/// every 10 ms), and no more often than a turn. Red where the clock is
/// asked again by the slot of its read: once the node answered, not until
/// the head moved 8 slots past the answer.
#[test]
fn a_node_that_answers_an_old_clock_is_asked_again_each_turn() {
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(genesis());
    assert!(within(5, || router.ready().ready()), "{:?}", router.ready());
    // From here the feed loses the clock, and the node's stays of FIRST:
    // twenty slots at once, then ten in a second.
    hands.all(clockless(FIRST + 1, 20));
    let started = hands.node.asked_of(&CLOCK_SYSVAR);
    let began = Instant::now();
    let mut s = FIRST + 21;
    while began.elapsed() < Duration::from_secs(1) {
        hands.all(clockless(s, 1));
        s += 1;
        std::thread::sleep(Duration::from_millis(100));
    }
    let asked = hands.node.asked_of(&CLOCK_SYSVAR) - started;
    let most = (began.elapsed().as_millis() / SHORT.clock_every.as_millis()) as usize + 2;
    assert!(
        (20..=most).contains(&asked),
        "{asked} reads, {most} at most"
    );
    router.stop();
}
