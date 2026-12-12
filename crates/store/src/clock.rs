//! **The chain's clock**, from the bytes of the `Clock` sysvar: its slot
//! at 0, its epoch at 16, its time at 32. A clock more than
//! [`CLOCK_BEHIND`] slots behind the head is not held: nothing that needs
//! the time is priced on it.

use dad_venue::Clock;

use crate::api::CLOCK_BEHIND;

/// The clock the sysvar's bytes say; `None` for bytes too short to.
pub(crate) fn read(data: &[u8]) -> Option<Clock> {
    let word = |at: usize| -> Option<[u8; 8]> { data.get(at..at + 8)?.try_into().ok() };
    Some(Clock {
        slot: u64::from_le_bytes(word(0)?),
        epoch: u64::from_le_bytes(word(16)?),
        unix_timestamp: i64::from_le_bytes(word(32)?),
    })
}

/// The clock, if it is no more than [`CLOCK_BEHIND`] slots behind `head`
/// (0 with no head).
pub(crate) fn fresh(clock: Clock, head: u64) -> Option<Clock> {
    (head.saturating_sub(clock.slot) <= CLOCK_BEHIND).then_some(clock)
}

#[cfg(test)]
mod tests {
    use dad_token::address::CLOCK_SYSVAR;

    use crate::api::kit::{slot, store, write};
    use crate::Origin;

    use super::*;

    fn clock(at: u64) -> Vec<u8> {
        let mut clock = vec![0u8; 40];
        clock[..8].copy_from_slice(&at.to_le_bytes());
        clock[16..24].copy_from_slice(&(at / 432_000).to_le_bytes());
        clock[32..40].copy_from_slice(&1_700_000_000i64.to_le_bytes());
        clock
    }

    /// **A clock 257 slots behind the head is none**: at 256 it is held;
    /// a newer one is held again; one that does not read is none.
    #[test]
    fn a_clock_more_than_256_slots_behind_the_head_is_not_held() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        w.put(
            write(CLOCK_SYSVAR, 1_000, &clock(1_000)),
            None,
            Origin::Feed,
        );
        let at = |s: u64| Clock {
            slot: s,
            unix_timestamp: 1_700_000_000,
            epoch: s / 432_000,
        };
        assert_eq!(
            store.clock(),
            Some(at(1_000)),
            "no head: nothing to be behind"
        );
        w.slot(&slot(1_000 + CLOCK_BEHIND));
        assert_eq!(store.clock(), Some(at(1_000)), "256 behind");
        w.slot(&slot(1_001 + CLOCK_BEHIND));
        assert_eq!(store.clock(), None, "257 behind");
        w.put(
            write(CLOCK_SYSVAR, 1_257, &clock(1_257)),
            None,
            Origin::Feed,
        );
        assert_eq!(store.clock(), Some(at(1_257)));
        w.put(write(CLOCK_SYSVAR, 1_258, &[1; 39]), None, Origin::Feed);
        assert_eq!(store.clock(), None, "39 bytes do not read");
    }
}
