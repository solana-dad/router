//! **What the loop drops unread**, each counted: the standby's events but
//! its slots, which only say it is alive ([`crate::standby()`]); what a
//! feed's queue still holds when it stops being of record; and, at the
//! queue, what a cut drops ([`crate::queue()`]). Nothing dropped reaches
//! the store: a cut's hole is noted and repaired, the standby is never
//! merged with the feed of record.

use std::time::Instant;

use dad_source::{Event, SlotStatus};

use crate::api::Report;
use crate::queue::Shared;

/// **Reads the standby's queue**: when it last gave a slot, the rest
/// dropped and counted.
pub(crate) fn standby(lane: &Shared<Event>, at: &mut Option<Instant>, r: &mut Report) {
    while let Ok(e) = lane.take() {
        match e {
            Event::Slot(s) if s.status != SlotStatus::Dead => *at = Some(Instant::now()),
            _ => r.dropped_standby += 1,
        }
    }
}

/// **What a feed's queue holds when it stops being of record**, dropped
/// and counted.
pub(crate) fn switched(lane: &Shared<Event>, r: &mut Report) {
    r.dropped_switched += lane.clear();
}
