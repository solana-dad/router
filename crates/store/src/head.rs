//! **The head**: the highest slot the slot lane showed.
//!
//! The head is none before the slot lane's first word: never a write's
//! slot, a snapshot's or the wall's. A write further than [`AHEAD`] past it
//! is stamped with it, and counted: a provider's clock never moves the
//! store's ahead. A dead slot never moves it. How far back the store
//! follows the chain without a hole is [`crate::coverage`]'s.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use dad_source::{SlotSeen, SlotStatus};

use crate::api::{SlotVerdict, AHEAD};

/// The head, which the writer moves and anyone reads.
#[derive(Debug, Default)]
pub(crate) struct Head {
    slot: AtomicU64,
    seen: AtomicBool,
    /// The slot a restart resumes from, set by a snapshot loaded whole
    /// ([`crate::snapshot::RESUME_MARGIN`] below the slot its header says
    /// settled); 0: none.
    resume: AtomicU64,
    /// The slot the writer last said the store follows the chain whole to
    /// ([`crate::Writer::settled`]); 0: none.
    settled: AtomicU64,
}

impl Head {
    /// The head; `None` before the slot lane's first slot.
    pub fn get(&self) -> Option<u64> {
        self.seen
            .load(Ordering::Acquire)
            .then(|| self.slot.load(Ordering::Acquire))
    }

    /// **The slot lane's word**, the writer's: the head moves to a slot
    /// higher than it, and not for a dead slot.
    pub fn slot(&self, s: &SlotSeen) -> SlotVerdict {
        let head = self.get();
        if s.status == SlotStatus::Dead {
            return SlotVerdict {
                head: head.unwrap_or(0),
                advanced: false,
                dead: true,
            };
        }
        let advanced = head.is_none_or(|head| s.slot > head);
        if advanced {
            self.slot.store(s.slot, Ordering::Release);
            self.seen.store(true, Ordering::Release);
        }
        SlotVerdict {
            head: self.get().unwrap_or(0),
            advanced,
            dead: false,
        }
    }

    /// **The slot a restart resumes from**: what the feed wrote after it
    /// is the start's hole, read by its blocks where it is short.
    pub fn resume(&self) -> Option<u64> {
        Some(self.resume.load(Ordering::Acquire)).filter(|s| *s != 0)
    }

    /// Sets [`Head::resume`].
    pub fn set_resume(&self, slot: u64) {
        self.resume.store(slot, Ordering::Release);
    }

    /// The slot the writer last said settled; 0: none.
    pub fn settled(&self) -> u64 {
        self.settled.load(Ordering::Acquire)
    }

    /// Sets [`Head::settled`].
    pub fn set_settled(&self, slot: u64) {
        self.settled.store(slot, Ordering::Release);
    }

    /// **A write's slot as the store takes it**, and whether it was
    /// stamped: one further than [`AHEAD`] past the head is the head's.
    pub fn stamp(&self, slot: u64) -> (u64, bool) {
        match self.get() {
            Some(head) if slot > head.saturating_add(AHEAD) => (head, true),
            _ => (slot, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use dad_token::address::CLOCK_SYSVAR;
    use dad_venue::Role;

    use crate::api::kit::{key, slot, store, write};
    use crate::{Got, Origin, Put};

    /// **A write 65 slots past the head is stamped with the head**, and
    /// counted; one 64 past is kept at its slot; with no head, nothing is
    /// stamped.
    #[test]
    fn a_write_more_than_64_slots_past_the_head_is_stamped() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        w.put(write(key(1), 9_000, &[1]), Some(Role::Pool), Origin::Feed);
        assert!(matches!(store.get(&key(1)), Got::Present(_, 9_000, _)));
        w.slot(&slot(100));
        w.put(write(key(2), 164, &[1]), Some(Role::Pool), Origin::Feed);
        assert!(matches!(store.get(&key(2)), Got::Present(_, 164, _)));
        w.put(write(key(3), 165, &[1]), Some(Role::Pool), Origin::Feed);
        assert!(matches!(store.get(&key(3)), Got::Present(_, 100, _)));
        w.absent(&key(2), 1_000);
        assert!(
            matches!(store.get(&key(2)), Got::Present(_, 164, _)),
            "an absence read at 1,000 is the head's, below the write"
        );
        assert_eq!(store.counts().stamped, 2, "the write, and the absence");
    }

    /// **The head is never a snapshot's**: after a snapshot's records are
    /// loaded and before the slot lane's first word, there is no head (and
    /// so the store is not ready); the first slot is the head, however far
    /// below the records it is.
    #[test]
    fn records_of_a_snapshot_leave_no_head() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        for n in 1..=50u8 {
            let put = w.put(
                write(key(n), 5_000 + u64::from(n), &[n]),
                Some(Role::Pool),
                Origin::Snapshot,
            );
            assert!(matches!(put, Put::New(_)));
        }
        let mut clock = vec![0u8; 40];
        clock[..8].copy_from_slice(&5_000u64.to_le_bytes());
        w.put(write(CLOCK_SYSVAR, 5_000, &clock), None, Origin::Snapshot);
        assert_eq!((store.head(), store.head.get()), (0, None));
        assert_eq!(store.clock(), None);
        let first = w.slot(&slot(4_000));
        assert!(first.advanced);
        assert_eq!(store.head(), 4_000);
        assert!(matches!(store.get(&key(50)), Got::Present(_, 5_050, _)));
    }
}
