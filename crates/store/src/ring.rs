//! **The balances that wait**: a token balance for an account no unit
//! wants yet waits here, the [`WAITING`] latest in the order they came,
//! for a unit to want its account: a transaction's balances may come
//! before the write that makes a pool want its vault. Those no more than
//! [`WAIT_SLOTS`] behind the head when it is wanted are put then.
//!
//! Beside the ring, how many balances wait for each key: a row wanted for
//! the first time looks through the ring only when something waits for
//! it. Most do not, and a ring is full while the feed runs, mostly of
//! wallets' balances.

use std::collections::{BTreeMap, VecDeque};

use dad_source::BalanceWrite;
use dad_venue::Address;

use crate::api::{WAITING, WAIT_SLOTS};

/// What one balance that waits is counted at.
pub(crate) const WAITED: u64 = std::mem::size_of::<BalanceWrite>() as u64;

#[derive(Debug, Default)]
pub(crate) struct Ring {
    waiting: VecDeque<BalanceWrite>,
    /// How many of `waiting` are each key's.
    of: BTreeMap<Address, u32>,
    /// The balances [`Ring::take`] looked at: what a test counts.
    #[cfg(test)]
    pub looked: u64,
    /// Keys taken out of the ring by a want: a list reused.
    taken: Vec<BalanceWrite>,
}

impl Ring {
    /// `b` waits; the oldest goes if [`WAITING`] did: whether one went.
    pub fn push(&mut self, b: &BalanceWrite) -> bool {
        let full = self.waiting.len() >= WAITING;
        if full {
            if let Some(gone) = self.waiting.pop_front() {
                self.less(&gone.account, 1);
            }
        }
        self.waiting.push_back(*b);
        *self.of.entry(b.account).or_insert(0) += 1;
        full
    }

    /// `n` fewer balances of `key` wait.
    fn less(&mut self, key: &Address, n: u32) {
        if let Some(count) = self.of.get_mut(key) {
            *count = count.saturating_sub(n);
            if *count == 0 {
                self.of.remove(key);
            }
        }
    }

    /// **The balances of `key`**, none of which waits after: those to put,
    /// no more than [`WAIT_SLOTS`] behind `head` (all, with no head), in
    /// the order they came, and how many there were.
    pub fn take(&mut self, key: &Address, head: Option<u64>) -> (Vec<BalanceWrite>, usize) {
        let mut taken = std::mem::take(&mut self.taken);
        taken.clear();
        if self.of.remove(key).is_none() {
            return (taken, 0);
        }
        #[cfg(test)]
        let looked = &mut self.looked;
        self.waiting.retain(|b| {
            #[cfg(test)]
            {
                *looked += 1;
            }
            let mine = b.account == *key;
            if mine {
                taken.push(*b);
            }
            !mine
        });
        let all = taken.len();
        taken.retain(|b| head.is_none_or(|head| b.slot.saturating_add(WAIT_SLOTS) >= head));
        (taken, all)
    }

    /// A list [`Ring::take`] gave, back for the next.
    pub fn give_back(&mut self, list: Vec<BalanceWrite>) {
        self.taken = list;
    }
}

#[cfg(test)]
mod tests {
    use dad_source::{SlotSeen, SlotStatus};

    use crate::api::kit::{key, store, OWNER};
    use crate::{Class, Got, UnitId};

    use super::*;

    fn balance(account: Address, slot: u64) -> BalanceWrite {
        BalanceWrite {
            account,
            mint: OWNER,
            wallet: OWNER,
            token_program: OWNER,
            amount: 5,
            before: Some(4),
            slot,
            tx_index: 0,
        }
    }

    /// **A row wanted for the first time looks through the ring only when
    /// a balance waits for it.** With the ring full of others' balances,
    /// a first want of a key nothing waits for looks at none of them; one
    /// of a key that waits looks through the ring once and takes its
    /// balance; the counts follow the ring as the oldest goes.
    #[test]
    fn a_first_want_looks_through_the_ring_only_when_something_waits() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        w.slot(&SlotSeen {
            slot: 100,
            parent: None,
            status: SlotStatus::Processed,
        });
        let waits = key(200);
        w.put_balance(&balance(waits, 100));
        for n in 0..WAITING as u64 - 1 {
            let mut k = [0u8; 32];
            k[..8].copy_from_slice(&n.to_le_bytes());
            w.put_balance(&balance(Address::new_from_array(k), 100));
        }
        assert_eq!(w.ring.waiting.len(), WAITING);
        for n in 1..=50 {
            w.want(key(n), UnitId(1), Class::Own);
        }
        assert_eq!(w.ring.looked, 0, "nothing waits for them");
        w.want(waits, UnitId(2), Class::Own);
        assert_eq!(w.ring.looked, WAITING as u64, "one look through the ring");
        assert!(matches!(store.get(&waits), Got::Present(_, 100, _)));
        assert!(!w.ring.of.contains_key(&waits));
        // The oldest pushed out takes its count with it.
        let first = Address::new_from_array([0; 32]);
        assert_eq!(w.ring.of.get(&first), Some(&1));
        w.put_balance(&balance(key(201), 100));
        w.put_balance(&balance(key(202), 100));
        assert_eq!(w.ring.of.get(&first), None);
        assert_eq!(
            w.ring.of.values().sum::<u32>() as usize,
            w.ring.waiting.len()
        );
    }
}
