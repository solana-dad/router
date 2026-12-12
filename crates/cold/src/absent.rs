//! **The accounts read not on chain** (`cold.absent`): an answer of
//! `null`, kept so that the next request for it is not read again.
//!
//! Only `null` is an absence: a read that failed, timed out or was
//! refused is no answer, and nothing of it is kept. An absence is kept
//! with the slot it was read at until a write of the account comes
//! ([`Absences::written`]), and goes when the part's bound needs room: the
//! one **least lately asked** goes first, never the one put or asked a
//! moment ago (an absence asked again is as fresh as the ask). Nothing
//! answered depends on it holding one: an absence it let go is read
//! again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_venue::Address;

/// **The part the absences are**: a memo of half a percent of the budget.
pub const PART: PartSpec = PartSpec {
    name: "cold.absent",
    tier: Tier::Memo,
    bound: Bound::Share { bps: 50, max: None },
};

/// What an absence is counted at: its address, its slot, its stamp, as
/// two maps hold them.
pub const ABSENT_BYTES: u64 = 48;

/// **What the absences hold, and let go.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AbsentStats {
    pub held: u64,
    pub bytes: u64,
    pub bound: u64,
    /// Let go for room, the least lately asked first.
    pub evicted: u64,
    /// Let go by a write of the account.
    pub written: u64,
    /// Asks it answered.
    pub hits: u64,
}

#[derive(Default)]
struct Held {
    /// Each absence: its slot, its stamp.
    keys: BTreeMap<Address, (u64, u64)>,
    /// By stamp: the least lately asked first.
    asked: BTreeSet<(u64, Address)>,
    stamp: u64,
    stats: AbsentStats,
}

/// **The absences.** See the [module](self).
pub struct Absences {
    ledger: Arc<Ledger>,
    part: PartId,
    held: Mutex<Held>,
    /// Whether it holds any: a write of an account is looked up only
    /// then.
    any: AtomicBool,
}

impl Absences {
    /// Absences counted in the part `part` of `ledger` ([`PART`]).
    pub fn new(ledger: Arc<Ledger>, part: PartId) -> Absences {
        Absences {
            ledger,
            part,
            held: Mutex::new(Held::default()),
            any: AtomicBool::new(false),
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// **`key` was read not on chain at `slot`**: kept, the freshest, the
    /// later slot where it was already.
    pub fn put(&self, key: Address, slot: u64) {
        let mut held = self.held();
        held.stamp += 1;
        let stamp = held.stamp;
        match held.keys.insert(key, (slot, stamp)) {
            Some((was, old)) => {
                held.asked.remove(&(old, key));
                if was > slot {
                    held.keys.insert(key, (was, stamp));
                }
            }
            None => self.ledger.charge(self.part, 1, ABSENT_BYTES),
        }
        held.asked.insert((stamp, key));
        let bound = self.ledger.bound(self.part);
        while held.keys.len() as u64 * ABSENT_BYTES > bound {
            let Some((_, old)) = held.asked.pop_first() else {
                break;
            };
            held.keys.remove(&old);
            held.stats.evicted += 1;
            self.ledger.evicted(self.part, 1, ABSENT_BYTES);
        }
        self.any.store(!held.keys.is_empty(), Ordering::Release);
    }

    /// **The slot `key` was read not on chain at**, where it is held: the
    /// ask makes it the freshest.
    pub fn get(&self, key: &Address) -> Option<u64> {
        if !self.any.load(Ordering::Acquire) {
            return None;
        }
        let mut held = self.held();
        held.stamp += 1;
        let stamp = held.stamp;
        let (slot, old) = *held.keys.get(key)?;
        held.keys.insert(*key, (slot, stamp));
        held.asked.remove(&(old, *key));
        held.asked.insert((stamp, *key));
        held.stats.hits += 1;
        Some(slot)
    }

    /// **A write of `key` came**: its absence, if held, is no more. One
    /// load where none is held.
    pub fn written(&self, key: &Address) {
        if !self.any.load(Ordering::Acquire) {
            return;
        }
        let mut held = self.held();
        if let Some((_, stamp)) = held.keys.remove(key) {
            held.asked.remove(&(stamp, *key));
            held.stats.written += 1;
            self.ledger.credit(self.part, 1, ABSENT_BYTES);
        }
        self.any.store(!held.keys.is_empty(), Ordering::Release);
    }

    /// What it holds, and let go.
    pub fn stats(&self) -> AbsentStats {
        let held = self.held();
        AbsentStats {
            held: held.keys.len() as u64,
            bytes: held.keys.len() as u64 * ABSENT_BYTES,
            bound: self.ledger.bound(self.part),
            ..held.stats
        }
    }
}
