//! **The watched inputs**: accounts the router needs whole and current
//! before it answers anything, the `Clock` and `Rent` sysvars. Each is a
//! pinned row, made with the store and never forgotten, filled by the
//! chain only (a snapshot's record never fills it), and read once per
//! write into a cell, which every thread loads with no lock.
//!
//! `Rent` gives a rate only as `dad_token::rent::rate` reads it: a copy
//! whose rate is above the highest mainnet has charged gives none, and a
//! leg that pays rent declines rather than overpay.

use dad_cells::Cell;
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_token::rent::{self, NoRate};
use dad_venue::{Address, Clock};

use crate::clock;

/// The accounts the store watches, made pinned with it.
pub(crate) const WATCHED: [Address; 2] = [CLOCK_SYSVAR, RENT_SYSVAR];

/// What the watched inputs read as, at their last write.
#[derive(Default)]
pub(crate) struct Watched {
    clock: Cell<Clock>,
    rent: Cell<Result<u64, NoRate>>,
}

impl Watched {
    /// **`key`'s row now holds `data`** (`None`: not the account's bytes,
    /// absent or awaiting them): what it reads as replaces what it read.
    pub fn written(&self, key: &Address, data: Option<&[u8]>) {
        if *key == CLOCK_SYSVAR {
            self.clock
                .replace(data.and_then(clock::read).map(std::sync::Arc::new));
        } else if *key == RENT_SYSVAR {
            let rate = data.map_or(Err(NoRate::NotTheSysvar), rent::rate);
            self.rent.replace(Some(std::sync::Arc::new(rate)));
        }
    }

    /// The clock, if held, read and fresh against `head`.
    pub fn clock(&self, head: u64) -> Option<Clock> {
        self.clock
            .with(|c| c.copied())
            .and_then(|c| clock::fresh(c, head))
    }

    /// The rate of rent, or why there is none.
    pub fn rent(&self) -> Result<u64, NoRate> {
        self.rent
            .with(|r| r.copied())
            .unwrap_or(Err(NoRate::NotTheSysvar))
    }
}

#[cfg(test)]
mod tests {
    use dad_token::rent::{rate_or_ceiling, NoRate};

    use crate::api::kit::{store, write};
    use crate::{Got, Origin, Put};

    use super::*;

    /// The bytes of a `Rent` sysvar: its rate, threshold and one byte.
    fn rent(per_byte: u64, threshold: f64) -> Vec<u8> {
        let mut rent = per_byte.to_le_bytes().to_vec();
        rent.extend_from_slice(&threshold.to_le_bytes());
        rent.push(50);
        rent
    }

    /// **A wrong `Rent` does not make anyone overpay**: a copy whose rate
    /// is above the highest mainnet has charged gives no rate, from the
    /// store's cell ([`crate::Store::rent`], what readiness and a build
    /// read) and from its bytes (`rate_or_ceiling`, what a leg reads):
    /// a leg that pays rent declines. The next right copy gives the rate
    /// again; a closed or unread one gives none, and a snapshot's is never
    /// taken, before the chain's or after. How many legs declined is the
    /// self-check's to count.
    #[test]
    fn a_rent_above_the_ceiling_gives_no_rate_and_a_leg_declines() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        assert_eq!(store.rent(), Err(NoRate::NotTheSysvar));
        // A snapshot's copy is refused before any copy of the chain's, while
        // the row still awaits its first bytes.
        let put = w.put(
            write(RENT_SYSVAR, 9, &rent(3_480, 2.0)),
            None,
            Origin::Snapshot,
        );
        assert!(matches!(put, Put::Older(_)), "{put:?}");
        assert_eq!(
            (store.rent(), store.get(&RENT_SYSVAR)),
            (Err(NoRate::NotTheSysvar), Got::NotHeld)
        );
        w.put(
            write(RENT_SYSVAR, 10, &rent(3_480, 2.0)),
            None,
            Origin::Feed,
        );
        assert_eq!(
            (store.rent(), rate_or_ceiling(&store)),
            (Ok(6_960), Ok(6_960))
        );
        for (slot, wrong) in [
            (11, rent(3_481, 2.0)),
            (12, rent(7_000, 1.0)),
            (13, rent(u64::MAX, 2.0)),
        ] {
            w.put(write(RENT_SYSVAR, slot, &wrong), None, Origin::Feed);
            assert_eq!(store.rent(), Err(NoRate::AboveTheCeiling), "slot {slot}");
            assert_eq!(rate_or_ceiling(&store), Err(NoRate::AboveTheCeiling));
        }
        w.put(
            write(RENT_SYSVAR, 14, &rent(3_480, 1.5)),
            None,
            Origin::Feed,
        );
        assert_eq!(store.rent(), Err(NoRate::Threshold));
        w.put(
            write(RENT_SYSVAR, 15, &rent(3_480, 2.0)),
            None,
            Origin::Feed,
        );
        assert_eq!(store.rent(), Ok(6_960));
        // A snapshot's copy, wrong or right, is never taken.
        w.put(
            write(RENT_SYSVAR, 99, &rent(9_999, 1.0)),
            None,
            Origin::Snapshot,
        );
        assert_eq!(store.rent(), Ok(6_960));
        w.absent(&RENT_SYSVAR, 16);
        assert_eq!(store.rent(), Err(NoRate::NotTheSysvar));
    }
}
