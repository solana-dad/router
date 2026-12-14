//! **The order of what comes in**: whether a write replaces what a row
//! holds, by where it came from, its slot and the stream's order. The
//! table of the [crate](crate) page, as one function.

use std::collections::HashMap;

use dad_source::WriteOrder;

use crate::api::Origin;
use crate::row::{Flags, Row};

/// **The slots below the newest whose transactions' places are kept**
/// ([`Places`]): a write of the feed comes up to a few slots after its
/// transaction.
pub(crate) const PLACES_SLOTS: u64 = 4;

/// **The places in their slots of the transactions told**
/// ([`crate::Writer::place`]), by the first bytes of their signatures: what
/// orders a write of the feed, which carries its transaction's signature
/// and no place, against a balance, which carries its place, at one slot.
/// Those of the newest slot told and the [`PLACES_SLOTS`] below it.
#[derive(Debug, Default)]
pub(crate) struct Places {
    newest: u64,
    by_cause: HashMap<[u8; 8], (u64, u32)>,
}

impl Places {
    /// The transaction `cause` is at `index` in `slot`.
    pub(crate) fn tell(&mut self, cause: [u8; 8], slot: u64, index: u32) {
        if slot > self.newest {
            self.newest = slot;
            let floor = slot.saturating_sub(PLACES_SLOTS);
            self.by_cause.retain(|_, (at, _)| *at >= floor);
        }
        if slot.saturating_add(PLACES_SLOTS) >= self.newest {
            self.by_cause.insert(cause, (slot, index));
        }
    }

    /// The place in `slot` of the transaction `cause`, where it was told.
    pub(crate) fn of(&self, cause: Option<[u8; 8]>, slot: u64) -> Option<u32> {
        let (at, index) = self.by_cause.get(&cause?)?;
        (*at == slot).then_some(*index)
    }

    /// What its table weighs.
    pub(crate) fn bytes(&self) -> u64 {
        (self.by_cause.capacity() * size_of::<([u8; 8], (u64, u32))>()) as u64
    }
}

/// What a write does to a row that holds an account or an absence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Replaces,
    /// At one slot, with no order between the two: the last to arrive
    /// replaces, counted.
    Ties,
    Older,
}

/// **Whether a write of `origin` at `slot` and `order` replaces what
/// `row` holds**; `place`, a write of the feed's place in its slot, where
/// its transaction's was told ([`Places`]). `left`: the row holds a write
/// of a slot the chain left, and the write is of a slot it did not: it
/// replaces, whatever their slots (a fork's slot can be above the slots
/// of the fork the chain took).
pub(crate) fn replaces(
    row: &Row,
    slot: u64,
    order: WriteOrder,
    origin: Origin,
    place: Option<u32>,
    left: bool,
) -> Verdict {
    if left && origin != Origin::Snapshot {
        return Verdict::Replaces;
    }
    let higher = |yes: bool| {
        if yes {
            Verdict::Replaces
        } else {
            Verdict::Older
        }
    };
    match origin {
        // A record replaces only an earlier record of a lower slot: an
        // account a save took twice loads at its fresher copy.
        Origin::Snapshot => higher(row.flags.origin() == Origin::Snapshot && slot > row.slot),
        // A read is the whole account: it replaces an image a balance made
        // at the image's own slot.
        Origin::Read => {
            higher(slot > row.slot || (row.flags.has(Flags::PARTIAL) && slot == row.slot))
        }
        // A balance put as a write has no place in its slot.
        Origin::Balance => higher(slot > row.slot),
        Origin::Feed if slot != row.slot => higher(slot > row.slot),
        // Both placed in the slot (a balance, or a write whose
        // transaction's place was told): the later place replaces, and at
        // the same one the write, the whole account.
        Origin::Feed if place.is_some() && row.flags.has(Flags::PLACED) => {
            higher(place.is_some_and(|p| u64::from(p) >= row.order))
        }
        Origin::Feed => {
            let ordered = match row.flags.origin() {
                Origin::Feed => order.within_session(WriteOrder(row.order)),
                _ => None,
            };
            match ordered {
                Some(o) => higher(o.is_gt()),
                None => Verdict::Ties,
            }
        }
    }
}
