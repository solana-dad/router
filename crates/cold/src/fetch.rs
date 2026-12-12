//! **A fetch**: what a request reads of what the router does not hold,
//! in rounds of one call each.
//!
//! One mechanism for a pool forgotten, a pool never seen and an account
//! not verified. The first round asks everything a request can name at
//! once (one call is about as long for one key as for forty-eight): the
//! candidates of its coins not held, the pools the directory notes for
//! them with the accounts each note names, and the two mints. Each later
//! round asks what the pools read in the one before name, up to
//! [`ROUNDS`]. A key is asked once a fetch ([`Plan::round`]); the keys of
//! one pool are asked in one call, so that the pool comes back whole, of
//! one slot (two accounts meant together, read apart, can be of two
//! moments).
//!
//! Only `null` is an absence ([`Plan::read`] counts them); a read that
//! failed is no answer of any kind, and nothing of it is kept.

use std::collections::BTreeSet;

use dad_source::{PoolNote, Read};
use dad_venue::Address;

/// **The most rounds of reads one fetch makes.**
pub const ROUNDS: u8 = 4;

/// **A fetch's plan**: what it asked, in how many rounds, and the slots
/// its reads were of.
#[derive(Debug, Default, Clone)]
pub struct Plan {
    asked: BTreeSet<Address>,
    rounds: u8,
    slots: Option<(u64, u64)>,
    read: u64,
    absent: u64,
}

impl Plan {
    pub fn new() -> Plan {
        Plan::default()
    }

    /// **The keys of the next round**: those of `keys` this fetch did not
    /// ask before, each once, in their order. `None` where none is new, or
    /// past [`ROUNDS`].
    pub fn round(&mut self, keys: impl IntoIterator<Item = Address>) -> Option<Vec<Address>> {
        if self.rounds >= ROUNDS {
            return None;
        }
        let fresh: Vec<Address> = keys
            .into_iter()
            .filter(|key| self.asked.insert(*key))
            .collect();
        if fresh.is_empty() {
            return None;
        }
        self.rounds += 1;
        Some(fresh)
    }

    /// **What one round read**: its `null`s counted, and the slots of the
    /// reads. Nothing is kept of them here: an absence is kept by the
    /// writer, from its landing, where it changed what the store held
    /// ([`Absences`](crate::absent::Absences), on the router's side), so that a `null` older than a
    /// write already applied is kept by no one.
    pub fn read(&mut self, reads: &[Read]) {
        for read in reads {
            self.read += 1;
            self.slots = Some(match self.slots {
                None => (read.slot, read.slot),
                Some((lo, hi)) => (lo.min(read.slot), hi.max(read.slot)),
            });
            if read.account.is_none() {
                self.absent += 1;
            }
        }
    }

    /// **`key` may be asked again** by a later round: its read was no
    /// answer of it this fetch could keep (a `null` from a node behind the
    /// slot it came to be wanted from).
    pub fn again(&mut self, key: &Address) {
        self.asked.remove(key);
    }

    /// Whether this fetch asked `key`.
    pub fn asked(&self, key: &Address) -> bool {
        self.asked.contains(key)
    }

    /// The rounds it made.
    pub fn rounds(&self) -> u8 {
        self.rounds
    }

    /// The least and the most slot its reads were of.
    pub fn slots(&self) -> Option<(u64, u64)> {
        self.slots
    }

    /// The accounts it read, and of them those not on chain.
    pub fn counts(&self) -> (u64, u64) {
        (self.read, self.absent)
    }
}

/// **The keys `notes` name** that `held` does not: each pool not held, then
/// the accounts its note names, appended to `out` in that order.
pub fn noted(notes: &[PoolNote], held: impl Fn(&Address) -> bool, out: &mut Vec<Address>) {
    for n in notes {
        if held(&n.pool) {
            continue;
        }
        out.push(n.pool);
        out.extend(n.reads.iter().copied().filter(|k| !held(k)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_venue::Account;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// **A key is asked once a fetch, in four rounds at most**: a round
    /// asks only what no round before it asked, in the order named, and
    /// none at all where nothing is new; past four rounds nothing more.
    /// Its reads' `null`s are counted, and the slots it read are said.
    ///
    /// Red (a key asked again): the second round asks the first's keys.
    #[test]
    fn a_key_is_asked_once_a_fetch_in_four_rounds_at_most() {
        let mut plan = Plan::new();
        assert_eq!(
            plan.round([key(1), key(2), key(1)]),
            Some(vec![key(1), key(2)])
        );
        assert_eq!(plan.round([key(2), key(3), key(1)]), Some(vec![key(3)]));
        assert_eq!(plan.round([key(1), key(3)]), None, "nothing new");
        assert_eq!(plan.round([key(4)]), Some(vec![key(4)]));
        assert_eq!(plan.round([key(5)]), Some(vec![key(5)]));
        assert_eq!(plan.rounds(), ROUNDS);
        assert_eq!(plan.round([key(6)]), None, "past four rounds");
        assert!(plan.asked(&key(3)) && !plan.asked(&key(6)));

        let account = Account {
            lamports: 1,
            data: vec![1].into(),
            owner: key(9),
        };
        plan.read(&[
            Read {
                key: key(1),
                slot: 30,
                account: Some(account),
            },
            Read {
                key: key(2),
                slot: 31,
                account: None,
            },
        ]);
        assert_eq!(plan.counts(), (2, 1));
        assert_eq!(plan.slots(), Some((30, 31)));
    }
}
