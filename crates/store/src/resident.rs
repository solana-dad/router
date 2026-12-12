//! **The kernel's figure of what the process holds.**
//!
//! What the ledger counts is not all the process holds: the allocator
//! keeps what was freed, and pages it rounds up to. The kernel says what
//! the process holds in its own words (on Linux, the line `VmRSS` of
//! `/proc/self/status`); the router reads them once a second and feeds the
//! figure to the ledger (`Ledger::resident`). Above 90 % of the limit the
//! figure sets what the ledger's parts may count together: what they
//! count now in the proportion of the room it leaves under the limit less
//! 5 %, and less by its excess where it is over. The state tier's bound
//! drops with it, and the store forgets down to the lower bound at its
//! next sweep.
//!
//! The store does no I/O: it reads the words it is given.

/// **The bytes the process holds, read from the kernel's words**: the
/// line `VmRSS:` of `/proc/self/status`, a number of kibibytes. `None`
/// where there is no such line or it does not read.
pub fn resident_bytes(status: &str) -> Option<u64> {
    let line = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?;
    let mut words = line.split_whitespace();
    let kib: u64 = words.next()?.parse().ok()?;
    match (words.next(), words.next()) {
        (Some("kB"), None) => kib.checked_mul(1024),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
    use dad_venue::Role;

    use super::resident_bytes;
    use crate::api::kit::{key, slot, write, OWNER};
    use crate::{Freed, Origin, Store, BALANCES, PARTS};

    /// The kernel's words, as Linux writes them, read to the byte; a line
    /// that does not read is no figure.
    #[test]
    fn the_kernels_words_read_to_the_byte() {
        let status = "Name:\tdad-router\nVmPeak:\t 9000 kB\nVmRSS:\t   12345 kB\nThreads:\t9\n";
        assert_eq!(resident_bytes(status), Some(12_345 * 1024));
        for wrong in [
            "VmRSS: 12345\n",
            "VmRSS: 12345 MB\n",
            "VmRSS: twelve kB\n",
            "VmRSS: 12345 kB extra\n",
            "VmHWM: 12345 kB\n",
            "",
            "VmRSS: 99999999999999999999 kB\n",
        ] {
            assert_eq!(resident_bytes(wrong), None, "{wrong:?}");
        }
    }

    /// **A figure of the kernel's over the limit less 5 % cuts the bound, and
    /// the store follows.** The other parts count what their bound allows,
    /// the store is at 85 % of its own; the kernel says the process holds
    /// 8 MiB more than the limit less 5 %: the state tier may hold 8 MiB
    /// less than it holds, and the store forgets down to 90 % of that at
    /// its next sweep, the oldest bucket first. A figure with room for the
    /// whole budget gives the bound back, and a sweep forgets nothing more.
    #[test]
    fn a_resident_figure_over_the_limit_less_its_headroom_cuts_the_bound_and_the_store_follows() {
        let limit = Limit::from_bytes(GIB).unwrap();
        let budget = limit.budget();
        let state = 64 << 20;
        let waiting = 4_096 * 168;
        let filler = PartSpec {
            name: "test.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(budget - state - waiting),
        };
        let parts = [PARTS[0], PARTS[1], BALANCES, filler];
        let (ledger, ids) = Ledger::new(Some(limit), &parts).unwrap();
        let ledger = Arc::new(ledger);
        // The other parts count what their bound allows.
        ledger.charge(ids[3], 1, budget - state - waiting);
        let store = Store::new(ledger.clone(), &[OWNER], 4);
        let mut w = store.writer().unwrap();
        w.slot(&slot(100_000));
        let rows = ledger.part("store.rows").unwrap();
        // Accounts alone of 16 KiB, a slot apart, until the store is at
        // 85 % of its bound.
        let data = vec![1u8; 16 << 10];
        let mut n = 0u32;
        while store.held() * 100 < ledger.bound(rows) * 85 {
            let k = dad_venue::Address::new_from_array({
                let mut k = [9u8; 32];
                k[..4].copy_from_slice(&n.to_le_bytes());
                k
            });
            w.put(
                write(k, 90_000 + u64::from(n), &data),
                Some(Role::Pool),
                Origin::Feed,
            );
            n += 1;
        }
        let whole = ledger.bound(rows);
        let swept = w.sweep(4_096, &mut |_| Freed::NOTHING);
        assert_eq!(swept.evicted, 0, "under its bound, nothing goes");
        // The process holds 8 MiB more than the limit less 5 %: the state
        // tier may hold 8 MiB less than it holds.
        let over = 8 << 20;
        let lower = store.held() - over;
        ledger.resident(limit.bytes() * 95 / 100 + over);
        assert_eq!(ledger.bound(rows), lower);
        let mut gone = Vec::new();
        w.sweep(4_096, &mut |v| {
            gone.push((100_000 - v.age) / 64);
            Freed::NOTHING
        });
        assert!(!gone.is_empty());
        assert!(
            store.held() * 100 < ledger.bound(rows) * 90,
            "down to 90 % of the lower bound"
        );
        assert!(
            gone.windows(2).all(|p| p[0] <= p[1]),
            "the oldest bucket first: {gone:?}"
        );
        assert_eq!(
            store.get(&key(1)),
            crate::Got::NotHeld,
            "nothing of that key was ever held"
        );
        // The figure falls to 80 % of the limit: room for the whole budget,
        // the bound is whole, and a sweep forgets nothing.
        ledger.resident(limit.bytes() / 100 * 80);
        assert_eq!(ledger.bound(rows), whole);
        let swept = w.sweep(4_096, &mut |_| Freed::NOTHING);
        assert_eq!(swept.evicted, 0);
    }
}
