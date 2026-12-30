//! The rules of 2.2 as functions of time and of what came, at the times
//! the router runs with: when a session is dead, when to ping and to ask
//! again, the wait between sessions, the holes of the slot lane, the fit
//! of the subscription, and what an endpoint's version says.

use std::time::{Duration, Instant};

use dad_source::{Abilities, Feed, FeedError, Gap, GapCause, OwnerFilter, Want};
use dad_source_yellowstone::request::{fit, CLOCK, RENT};
use dad_source_yellowstone::session::{Backoff, Clocks, Slots, REMEMBERED};
use dad_source_yellowstone::update::{SlotUpdate, Status};
use dad_source_yellowstone::version::{abilities, protocol};
use dad_source_yellowstone::{Settings, Timing, Yellowstone};
use dad_venue::Address;

fn key(n: u32) -> Address {
    let mut b = [9; 32];
    b[..4].copy_from_slice(&n.to_le_bytes());
    Address::new_from_array(b)
}

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn s(n: u64) -> Duration {
    Duration::from_secs(n)
}

#[test]
fn the_times_are_those_of_the_design() {
    let t = Timing::default();
    assert_eq!(
        (t.connect, t.subscribe, t.keepalive, t.keepalive_timeout),
        (s(10), s(10), s(10), s(10))
    );
    assert_eq!(t.silent, s(15));
    assert_eq!(
        (t.backoff_first, t.backoff_most, t.backoff_kept),
        (s(1), s(30), s(10))
    );
    assert_eq!((t.resubscribe, t.quiet, t.full), (s(2), s(10), s(2)));
    assert_eq!(REMEMBERED, 512);
}

/// **A session silent 15 s ends**, from its last slot, or its opening
/// if none came; a ping, a pong or an account in between do not count.
#[test]
fn a_session_with_no_slot_for_15_s_is_dead_and_pings_do_not_count() {
    let t0 = Instant::now();
    let c = Clocks::new(Timing::default(), t0);
    assert!(!c.due(t0 + s(15) - ms(1)).silent);
    assert!(c.due(t0 + s(15)).silent, "no slot since it opened");

    let mut c = Clocks::new(Timing::default(), t0);
    c.heard(t0 + s(1), true);
    for i in 2..30 {
        // A message every second that is not a slot: a ping answered.
        c.heard(t0 + s(i), false);
        c.pinged(t0 + s(i));
    }
    assert!(!c.due(t0 + s(16) - ms(1)).silent);
    assert!(c.due(t0 + s(16)).silent, "15 s after its last slot");
    assert_eq!(c.next(), t0 + s(16));
}

#[test]
fn the_wait_between_sessions_doubles_from_1_s_to_30_s_and_is_1_s_again_after_10_s_of_slots() {
    let mut b = Backoff::new(Timing::default());
    let waits: Vec<u64> = (0..8).map(|_| b.wait().as_secs()).collect();
    assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30, 30]);

    let t0 = Instant::now();
    let mut c = Clocks::new(Timing::default(), t0);
    c.heard(t0 + s(1), true);
    c.heard(t0 + s(11) - ms(1), true);
    assert!(!c.kept(), "slots for less than 10 s");
    c.heard(t0 + s(11), true);
    assert!(c.kept(), "slots for 10 s");
    b.kept();
    assert_eq!(b.wait(), s(1));
    assert_eq!(b.wait(), s(2));
}

#[test]
fn a_changed_want_is_asked_2_s_after_it_first_changed() {
    let t0 = Instant::now();
    let mut c = Clocks::new(Timing::default(), t0);
    assert!(!c.due(t0 + s(100)).resubscribe, "nothing changed");
    c.changed(t0 + s(3));
    // A later change does not put it off.
    c.changed(t0 + s(4));
    assert!(!c.due(t0 + s(5) - ms(1)).resubscribe);
    assert!(c.due(t0 + s(5)).resubscribe);
    c.asked();
    assert!(!c.due(t0 + s(6)).resubscribe);
    c.changed(t0 + s(7));
    assert!(c.due(t0 + s(9)).resubscribe);
}

/// **A client's ping on a quiet stream**, 10 s after the last message
/// or the last ping.
#[test]
fn a_quiet_stream_is_pinged_after_10_s() {
    let t0 = Instant::now();
    let mut c = Clocks::new(Timing::default(), t0);
    c.heard(t0 + s(2), true);
    assert!(!c.due(t0 + s(12) - ms(1)).ping);
    assert!(c.due(t0 + s(12)).ping);
    c.pinged(t0 + s(12));
    assert!(!c.due(t0 + s(22) - ms(1)).ping);
    assert!(c.due(t0 + s(22)).ping);
    // Anything heard puts it off.
    c.heard(t0 + s(21), false);
    assert!(!c.due(t0 + s(22)).ping);
}

fn slot(n: u64, parent: Option<u64>, status: Status) -> SlotUpdate {
    SlotUpdate {
        slot: n,
        parent,
        status,
    }
}

/// The one hole a slot's update shows, if any.
trait One {
    fn one(&mut self, s: &SlotUpdate) -> Option<Gap>;
}

impl One for Slots {
    fn one(&mut self, s: &SlotUpdate) -> Option<Gap> {
        let [a, b] = self.slot(s);
        assert!(a.is_none() || b.is_none(), "two holes: {a:?} {b:?}");
        a.or(b)
    }
}

fn processed(n: u64, parent: u64) -> SlotUpdate {
    slot(n, Some(parent), Status::Processed)
}

/// **A missing parent is a gap, a skipped slot none**: slot 105 never
/// came and 106 names it; 108 was skipped by its leader and 109 names
/// 107.
#[test]
fn a_missing_parent_is_a_gap_and_a_skipped_slot_none() {
    let mut l = Slots::new();
    l.opened();
    assert_eq!(l.tip(100), None, "no session before");
    assert_eq!(
        l.one(&processed(100, 99)),
        None,
        "its parent is before the session"
    );
    for n in 101..=104 {
        assert_eq!(l.one(&processed(n, n - 1)), None);
    }
    assert_eq!(
        l.one(&processed(106, 105)),
        Some(Gap {
            last: 104,
            resume: 106,
            cause: GapCause::ParentMissing
        })
    );
    // Said once: its other statuses name the same parent.
    assert_eq!(l.one(&slot(106, Some(105), Status::Confirmed)), None);
    assert_eq!(l.one(&processed(107, 106)), None);
    assert_eq!(l.one(&processed(109, 107)), None, "108 was skipped");
    // Two slots lost: from the last seen below them.
    assert_eq!(
        l.one(&processed(112, 111)),
        Some(Gap {
            last: 109,
            resume: 112,
            cause: GapCause::ParentMissing
        })
    );
    // A slot of the session seen by a status the router does not read
    // is seen all the same.
    assert_eq!(l.one(&slot(113, None, Status::FirstShredReceived)), None);
    assert_eq!(l.one(&processed(114, 113)), None);
    assert_eq!(l.head(), Some(114));
}

#[test]
fn a_parent_older_than_the_slots_remembered_is_not_judged() {
    // A parent within them that never came: from the last slot seen.
    let mut l = Slots::new();
    l.opened();
    assert_eq!(l.one(&processed(1_000, 999)), None);
    assert_eq!(
        l.one(&processed(2_000, 1_999)),
        Some(Gap {
            last: 1_000,
            resume: 2_000,
            cause: GapCause::ParentMissing
        })
    );
    // A fork from further back than the slots remembered: not judged.
    let mut l = Slots::new();
    l.opened();
    for n in 1_000..=1_600 {
        l.one(&processed(n, n - 1));
    }
    assert_eq!(l.one(&processed(1_601, 1_001)), None);
    assert_eq!(
        l.one(&processed(1_602, 1_595)),
        None,
        "a fork from a slot seen"
    );
}

/// **An account's old state does not open a hole of its age**: a provider
/// that sends each account's last write as a session opens sends it at the
/// slot it was written at, days before the hole. The first slot after it
/// names a parent the session never saw: the hole is the detach's alone.
#[test]
fn an_old_write_at_a_sessions_start_makes_no_hole_of_its_age() {
    let mut l = Slots::new();
    l.opened();
    for n in 1_000_000..=1_000_010 {
        l.one(&processed(n, n - 1));
    }
    l.closed(GapCause::Detached, None);
    l.opened();
    assert_eq!(l.tip(200_000), None, "an old write ends no hole");
    assert_eq!(
        l.slot(&processed(1_000_040, 1_000_039)),
        [
            Some(Gap {
                last: 1_000_010,
                resume: 1_000_040,
                cause: GapCause::Detached
            }),
            None
        ]
    );
}

/// **A real hole is said whole, however long**: the same old write before
/// it, and 5,000 slots lost. The hole runs from the last whole slot to the
/// first of the session, no shorter for the write; and what the session
/// loses after it is said as in any other.
#[test]
fn a_long_hole_is_said_whole_past_an_old_write() {
    let mut l = Slots::new();
    l.opened();
    for n in 1_000_000..=1_000_010 {
        l.one(&processed(n, n - 1));
    }
    l.closed(GapCause::Detached, None);
    l.opened();
    assert_eq!(l.tip(200_000), None, "an old write ends no hole");
    assert_eq!(
        l.tip(1_005_010),
        Some(Gap {
            last: 1_000_010,
            resume: 1_005_010,
            cause: GapCause::Detached
        })
    );
    assert_eq!(l.one(&processed(1_005_010, 1_005_009)), None);
    assert_eq!(
        l.one(&processed(1_005_013, 1_005_012)),
        Some(Gap {
            last: 1_005_010,
            resume: 1_005_013,
            cause: GapCause::ParentMissing
        })
    );
}

/// **The accounts a start is given are not where it begins**: the first
/// session of a router opens with each account's last write, said to be so.
/// The first slot after them shows no hole, where one from the oldest write
/// had the whole store read again at each start.
#[test]
fn the_state_a_first_session_opens_with_makes_no_hole() {
    let mut l = Slots::new();
    l.opened();
    for old in [200_000, 999_000, 1_000_020] {
        assert_eq!(l.write(old, true), None);
    }
    assert_eq!(l.slot(&processed(1_000_040, 1_000_039)), [None, None]);
    // A write of the session is one of the tip, as ever.
    assert_eq!(l.write(1_000_041, false), None);
    l.closed(GapCause::Detached, None);
    l.opened();
    assert_eq!(l.write(1_000_050, true), None, "it ends no hole either");
    assert_eq!(
        l.write(1_000_060, false),
        Some(Gap {
            last: 1_000_040,
            resume: 1_000_060,
            cause: GapCause::Detached
        })
    );
}

/// **The hole of a detach** is from the head, the highest slot seen
/// processed, to the next session's first slot, said as that slot comes.
#[test]
fn the_hole_of_a_detach_is_from_the_head_to_the_next_sessions_first_slot() {
    let mut l = Slots::new();
    l.opened();
    for n in 100..=104 {
        l.one(&processed(n, n - 1));
    }
    // Interslot news of a later slot does not move the head.
    l.one(&slot(105, None, Status::FirstShredReceived));
    l.closed(GapCause::Detached, None);
    l.opened();
    assert_eq!(
        l.tip(110),
        Some(Gap {
            last: 104,
            resume: 110,
            cause: GapCause::Detached
        })
    );
    assert_eq!(l.tip(111), None, "once");

    // A cut loses what the router did not take, from its lowest slot.
    l.one(&processed(110, 109));
    l.closed(GapCause::Overflow, Some(108));
    // A session refused in between leaves the hole where it was.
    l.opened();
    l.closed(GapCause::Detached, None);
    l.opened();
    assert_eq!(
        l.tip(115),
        Some(Gap {
            last: 107,
            resume: 115,
            cause: GapCause::Overflow
        })
    );
}

fn want(keys: Vec<Address>, programs: Vec<Address>) -> Want {
    Want {
        owners: Vec::new(),
        keys,
        programs,
    }
}

/// 1,500 keys on a limit of 1,000 are not cut in silence.
/// The sysvars and the programs first, then the router's order; the 500
/// left out are listed, for the router to read on a timer.
#[test]
fn keys_over_the_limit_are_ranked_and_the_rest_listed() {
    let mut keys: Vec<Address> = (0..1_498).map(key).collect();
    keys.push(RENT);
    keys.push(CLOCK);
    let programs = vec![key(1_400), key(1_401)];
    let f = fit(&want(keys.clone(), programs), 1_000, 1, &[]);
    assert_eq!(f.keys.len(), 1_000);
    assert_eq!(f.left_out.len(), 500);
    assert_eq!(&f.keys[..4], &[RENT, CLOCK, key(1_400), key(1_401)]);
    assert_eq!(&f.keys[4..], &keys[..996]);
    let mut rest: Vec<Address> = keys[996..1_498].to_vec();
    rest.retain(|k| *k != key(1_400) && *k != key(1_401));
    assert_eq!(f.left_out, rest);

    // Under the limit, nothing is left out; a key asked twice is asked
    // once; one over the message limit is never asked by key.
    let f = fit(
        &want(vec![key(1), key(2), key(1)], vec![]),
        1_000,
        1,
        &[key(2)],
    );
    assert_eq!((f.keys, f.left_out), (vec![key(1)], vec![]));
}

fn owner(o: u32, prefix: &[u8], len: Option<u32>) -> OwnerFilter {
    OwnerFilter {
        owner: key(o),
        prefix: prefix.to_vec(),
        len,
        at: None,
    }
}

#[test]
fn owner_filters_over_the_limit_are_merged_per_owner_then_into_one() {
    let w = Want {
        owners: vec![
            owner(1, &[1], Some(8)),
            owner(1, &[2], Some(9)),
            owner(2, &[3], None),
        ],
        keys: Vec::new(),
        programs: Vec::new(),
    };
    let f = fit(&w, 1_000, 3, &[]);
    assert!(!f.merged);
    assert_eq!((f.owners.len(), f.owner_filters(3)), (3, 3));
    let f = fit(&w, 1_000, 2, &[]);
    assert!(f.merged);
    assert_eq!(f.owners, vec![owner(1, &[], None), owner(2, &[], None)]);
    assert_eq!(f.owner_filters(2), 2);
    let f = fit(&w, 1_000, 1, &[]);
    assert!(f.merged);
    assert_eq!(f.owner_filters(1), 1, "one filter of both owners");
}

#[test]
fn an_endpoints_version_says_the_protocols_abilities_and_what_it_adds() {
    assert_eq!(abilities("{\"version\":\"made-up\"}"), Some(protocol()));
    let p = protocol();
    assert!(p.transactions && p.block_meta && p.slot_parents && p.dead_slots);
    assert!(p.write_order && p.cause);
    assert!(!p.gap_notice && p.from_slot.is_none());
    assert_eq!(
        (p.max_keys, p.max_owner_filters, p.max_message_bytes),
        (1_000, 1, 64 << 20)
    );
    let said = abilities(
        "{\"version\":{\"proto\":\"x\"},\"extra\":{\"abilities\":{\
         \"max_keys\":20000,\"max_owner_filters\":64,\"cause\":false,\
         \"max_message_bytes\":\"many\",\"slot_parents\":1}}}",
    )
    .expect("a version");
    assert_eq!((said.max_keys, said.max_owner_filters), (20_000, 64));
    assert!(!said.cause, "said off");
    assert!(said.slot_parents, "a number is not a boolean: not read");
    assert_eq!(said.max_message_bytes, 64 << 20, "a text is not a number");
    assert_eq!(abilities("{\"name\":\"x\"}"), None, "no version");
    assert_eq!(abilities("not json"), None);
    assert_eq!(abilities("[1]"), None);
    assert_eq!(Abilities::default(), Abilities::baseline());
}

/// An endpoint is a scheme, a host and a port; anything else is a
/// setting that cannot work, said without repeating it. A feed whose
/// abilities a setting says asks the endpoint nothing to start.
#[test]
fn an_endpoint_is_a_host_and_a_port_and_a_bad_one_is_a_setting() {
    let with = |endpoint: &str| {
        Yellowstone::connect(Settings {
            abilities: Some(Abilities::baseline()),
            ..Settings::new(endpoint)
        })
    };
    for good in [
        "http://127.0.0.1:10000",
        "https://made-up.example",
        "https://made-up.example:443/",
        "https://[::1]:8443",
        "http://[::1]",
    ] {
        let feed = with(good).unwrap_or_else(|e| panic!("{good}: {e}"));
        assert_eq!(feed.abilities(), Abilities::baseline());
    }
    for bad in [
        "made-up.example:443",
        "ftp://made-up.example",
        "https://",
        "https://made-up.example/a-key-in-the-path",
        "https://someone@made-up.example",
        "https://made-up.example:port",
        "https://[::1:443",
        "https://:443",
    ] {
        match with(bad) {
            Err(FeedError::Setting(why)) => {
                assert!(
                    !why.contains("made-up") && !why.contains("someone"),
                    "{why}"
                )
            }
            other => panic!("{bad}: {other:?}"),
        }
    }
}
