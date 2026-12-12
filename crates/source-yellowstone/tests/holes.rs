//! The holes of the slot lane where the stream's news lags its tip:
//! confirmed and finalized statuses and block meta come slots after the
//! writes of their slot, so they neither end a hole nor anchor a session.
//! Each case is an event of the stream, as the feed hands it to the lane.

use dad_source::{Gap, GapCause};
use dad_source_yellowstone::session::Slots;
use dad_source_yellowstone::update::{SlotUpdate, Status};

/// An event of the stream, by what the lane is told of it.
enum Ev {
    /// A slot's update.
    S(u64, Option<u64>, Status),
    /// An account written, or a transaction, at a slot.
    Write(u64),
    /// A block's meta, of a slot behind the tip.
    Meta,
}

use Ev::{Meta, Write, S};
use Status::{Confirmed, Finalized, Processed};

/// What the lane says of `events`, in order, as the feed asks it.
fn holes(l: &mut Slots, events: Vec<Ev>) -> Vec<Gap> {
    let mut out = Vec::new();
    for e in events {
        match e {
            S(slot, parent, status) => out.extend(
                l.slot(&SlotUpdate {
                    slot,
                    parent,
                    status,
                })
                .into_iter()
                .flatten(),
            ),
            Write(slot) => out.extend(l.tip(slot)),
            // A block's meta lags the tip: the feed tells the lane
            // nothing of it.
            Meta => {}
        }
    }
    out
}

fn detached(last: u64, resume: u64) -> Gap {
    Gap {
        last,
        resume,
        cause: GapCause::Detached,
    }
}

/// A session that saw 100 and 101 processed breaks; 102 is processed
/// while none is open. The next one begins with the confirmations of
/// 101 and 102: they lag, and the hole stays open until the account at
/// 103, the first event past it.
#[test]
fn a_hole_stays_open_past_lagging_statuses_until_an_event_after_it() {
    let mut l = Slots::new();
    l.opened();
    holes(
        &mut l,
        vec![S(100, Some(99), Processed), S(101, Some(100), Processed)],
    );
    l.closed(GapCause::Detached, None);
    l.opened();
    let said = holes(
        &mut l,
        vec![
            S(101, Some(100), Confirmed),
            S(102, Some(101), Confirmed),
            Meta,
            Write(103),
            S(103, Some(102), Processed),
        ],
    );
    assert_eq!(said, [detached(101, 103)]);
}

/// Without parents: the next session begins with a slot finalized long
/// ago, which neither ends the hole nor is the session's first slot.
#[test]
fn a_finalized_slot_long_behind_ends_no_hole() {
    let mut l = Slots::new();
    l.opened();
    holes(
        &mut l,
        vec![S(100, None, Processed), S(101, None, Processed)],
    );
    l.closed(GapCause::Detached, None);
    l.opened();
    let said = holes(
        &mut l,
        vec![S(68, None, Finalized), Meta, S(103, None, Processed)],
    );
    assert_eq!(said, [detached(101, 103)]);
}

/// A session's first news a finalized slot 32 behind: the slots between
/// it and the tip came before the session, and none is a missing parent.
#[test]
fn a_lagging_status_is_not_where_a_session_begins() {
    let mut l = Slots::new();
    l.opened();
    let said = holes(
        &mut l,
        vec![S(968, Some(967), Finalized), S(1_000, Some(999), Processed)],
    );
    assert_eq!(said, []);
}

/// A session that saw writes and no slot's status leaves a hole all the
/// same: from before its highest write.
#[test]
fn a_session_with_writes_and_no_status_leaves_a_hole() {
    let mut l = Slots::new();
    l.opened();
    holes(&mut l, vec![Write(50), Write(49)]);
    l.closed(GapCause::Detached, None);
    l.opened();
    assert_eq!(holes(&mut l, vec![Write(60)]), [detached(49, 60)]);
}

/// A session that begins at the head has lost what was written after it
/// began and before its stream reached the router: the hole stays open
/// until the first event past the head, and is that one slot.
#[test]
fn a_session_that_begins_at_the_head_ends_its_hole_at_the_next_slot() {
    let mut l = Slots::new();
    l.opened();
    holes(&mut l, vec![S(115, Some(114), Processed)]);
    l.closed(GapCause::Detached, None);
    l.opened();
    assert_eq!(
        holes(&mut l, vec![Write(115), S(115, Some(114), Processed)]),
        []
    );
    assert_eq!(
        holes(&mut l, vec![S(116, Some(115), Processed)]),
        [detached(115, 116)]
    );
}
