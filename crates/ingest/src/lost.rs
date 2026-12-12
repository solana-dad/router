//! **Lost writes**: a write a transaction made that never reached the
//! store.
//!
//! For every successful transaction, each account it passed writable to
//! an instruction of the program that owns it, held by the store and
//! claimed by a venue in a role other than a config (a config its swaps
//! never write), is **expected** at the transaction's slot. [`DELAY`]
//! slots later, an account the store still holds below that slot missed
//! the write: it is read alone, at most once every [`EVERY`] slots, with
//! no hole made and nothing else read. A read below the write is no
//! answer: it is asked again [`EVERY`] slots later; a read that failed is
//! asked again at once. None is dropped.
//!
//! The expectations wait in a queue of [`EXPECTED`]: full, it forgets its
//! oldest, counted, and the newest are judged.

use std::collections::{BTreeMap, VecDeque};

use dad_source::{AccountWrite, TxSeen, WriteOrder};
use dad_store::{Address, Got, Role, Store};

use crate::api::{Follower, Report};

/// **The expectations held at most**: past it the oldest is forgotten.
pub const EXPECTED: usize = 16_384;

/// **How many slots after its transaction a write is judged**: the time
/// an honest feed takes to stream it, four times over.
pub const DELAY: u64 = 64;

/// **The fewest slots between two reads of one lost account.**
pub const EVERY: u64 = 75;

/// A lost account to read: the slot it must be read at or past, and the
/// head from which it may be asked.
#[derive(Debug, Clone, Copy)]
struct Wanted {
    slot: u64,
    from: u64,
}

#[derive(Debug)]
pub(crate) struct Lost {
    bound: usize,
    /// What is expected, in the order it was: the key and the slot.
    expected: VecDeque<(Address, u64)>,
    /// The accounts to read.
    wanted: BTreeMap<Address, Wanted>,
    /// The head each account was last asked at: none asked again within
    /// [`EVERY`] slots.
    asked: BTreeMap<Address, u64>,
}

impl Default for Lost {
    fn default() -> Lost {
        Lost::new(EXPECTED)
    }
}

impl Lost {
    pub fn new(bound: usize) -> Lost {
        Lost {
            bound: bound.max(1),
            expected: VecDeque::new(),
            wanted: BTreeMap::new(),
            asked: BTreeMap::new(),
        }
    }

    /// **The writes `tx` made**, expected at `slot`: its slot as the store
    /// takes it (the head's where it is far past it).
    pub fn transaction<F: Follower>(
        &mut self,
        tx: &TxSeen,
        slot: u64,
        store: &Store,
        f: &F,
        r: &mut Report,
    ) {
        if !tx.ok {
            return;
        }
        let mut seen: Vec<Address> = Vec::new();
        for ix in &tx.instructions {
            let Some(program) = tx.keys.get(usize::from(ix.program)) else {
                continue;
            };
            for at in &ix.accounts {
                let at = usize::from(*at);
                let (Some(key), Some(true)) = (tx.keys.get(at), tx.writable.get(at).copied())
                else {
                    continue;
                };
                if seen.contains(key) {
                    continue;
                }
                let Got::Present(account, ..) = store.get(key) else {
                    continue;
                };
                if account.owner != *program {
                    continue;
                }
                let held = AccountWrite {
                    key: *key,
                    owner: account.owner,
                    lamports: account.lamports,
                    data: account.data,
                    slot: tx.slot,
                    order: WriteOrder::UNKNOWN,
                    cause: None,
                };
                if matches!(f.role(&held), None | Some(Role::Config)) {
                    continue;
                }
                seen.push(*key);
                self.expect(*key, slot, r);
            }
        }
    }

    /// `key` is expected at `slot`; the oldest expectation goes if the
    /// queue is full.
    pub fn expect(&mut self, key: Address, slot: u64, r: &mut Report) {
        if self.expected.len() >= self.bound {
            self.expected.pop_front();
            r.lost_forgotten += 1;
        }
        self.expected.push_back((key, slot));
        r.lost_expected += 1;
    }

    /// **Judges what is due at `head`**: an account held at or past its
    /// write is covered; one held below it missed it, and is read alone,
    /// once [`EVERY`] slots passed since it was last asked where it was
    /// asked lately; one not held is not judged.
    pub fn judge(&mut self, head: u64, store: &Store, r: &mut Report) {
        self.asked.retain(|_, at| head < at.saturating_add(EVERY));
        while let Some(&(key, slot)) = self.expected.front() {
            if slot.saturating_add(DELAY) > head {
                break;
            }
            self.expected.pop_front();
            let held = match store.get(&key) {
                Got::Present(_, held, _) | Got::Absent(held) => held,
                Got::NotHeld => {
                    r.lost_unjudged += 1;
                    continue;
                }
            };
            if held >= slot {
                r.lost_covered += 1;
                continue;
            }
            r.lost_missed += 1;
            // Asked within [`EVERY`] slots: asked again once they passed,
            // for the later write too.
            let from = self
                .asked
                .get(&key)
                .map_or(head, |at| at.saturating_add(EVERY));
            let wanted = self.wanted.entry(key).or_insert(Wanted { slot, from });
            wanted.slot = wanted.slot.max(slot);
        }
    }

    /// **The next accounts to read**, `most` at most: those due at
    /// `head`, asked now. One the store holds at or past its write since
    /// needs no read; one no longer held, none either.
    pub fn next(&mut self, head: u64, store: &Store, most: usize, r: &mut Report) -> Vec<Address> {
        let mut keys = Vec::new();
        let mut done = Vec::new();
        for (key, wanted) in &self.wanted {
            if keys.len() >= most {
                break;
            }
            if wanted.from > head {
                continue;
            }
            match store.get(key) {
                Got::Present(_, held, _) | Got::Absent(held) if held < wanted.slot => {
                    keys.push(*key);
                }
                _ => done.push(*key),
            }
        }
        for key in done {
            self.wanted.remove(&key);
        }
        for key in &keys {
            if let Some(wanted) = self.wanted.get_mut(key) {
                // Asked: not again until answered, or [`EVERY`] slots.
                wanted.from = u64::MAX;
            }
            self.asked.insert(*key, head);
            r.lost_asked += 1;
        }
        keys
    }

    /// `key` was read at `slot`: at or past its write, done; below it,
    /// asked again [`EVERY`] slots on.
    pub fn read(&mut self, key: &Address, slot: u64, head: u64, r: &mut Report) {
        let Some(wanted) = self.wanted.get_mut(key) else {
            return;
        };
        if slot >= wanted.slot {
            self.wanted.remove(key);
            r.lost_read += 1;
        } else {
            wanted.from = head.saturating_add(EVERY);
        }
    }

    /// The read of `keys` failed, or was dropped: asked again at once.
    pub fn failed(&mut self, keys: &[Address]) {
        for key in keys {
            if let Some(wanted) = self.wanted.get_mut(key) {
                wanted.from = 0;
            }
        }
    }

    /// Accounts waiting to be read.
    pub fn backlog(&self) -> usize {
        self.wanted.len()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dad_budget::Ledger;
    use dad_source::{IxSeen, SlotSeen, SlotStatus};
    use dad_store::{Origin, PARTS};

    use super::*;
    use crate::model::Recorder;

    const PROGRAM: Address = Address::new_from_array([0xEE; 32]);
    const OTHER: Address = Address::new_from_array([0xDD; 32]);

    fn key(n: u16) -> Address {
        let mut bytes = [0u8; 32];
        bytes[..2].copy_from_slice(&n.to_le_bytes());
        bytes[31] = 1;
        Address::new_from_array(bytes)
    }

    fn store() -> Store {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        Store::new(Arc::new(ledger), &[PROGRAM, OTHER], 4)
    }

    fn write(k: Address, owner: Address, slot: u64) -> AccountWrite {
        AccountWrite {
            key: k,
            owner,
            lamports: 1,
            data: vec![1; 8].into(),
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        }
    }

    fn tx(slot: u64, keys: Vec<Address>, writable: Vec<bool>, ixs: Vec<(u8, Vec<u8>)>) -> TxSeen {
        TxSeen {
            signature: [slot as u8; 64],
            slot,
            index: 0,
            ok: true,
            keys,
            writable,
            instructions: ixs
                .into_iter()
                .enumerate()
                .map(|(n, (program, accounts))| IxSeen {
                    program,
                    accounts,
                    data: Vec::new(),
                    outer: n as u16,
                    inner: None,
                    stack_height: None,
                })
                .collect(),
            balances: Vec::new(),
        }
    }

    /// **Expected only where the owner's program is passed the account
    /// writable**: not a config, not an account another program got, not
    /// one read only, not one the store does not hold, not a failed
    /// transaction.
    #[test]
    fn a_write_is_expected_where_its_program_was_passed_it_writable() {
        let store = store();
        let mut w = store.writer().unwrap();
        let f = Recorder::new().claims(PROGRAM, Role::Pool);
        let config = Recorder::new().claims(PROGRAM, Role::Config);
        for n in 1..=4 {
            w.put(write(key(n), PROGRAM, 10), Some(Role::Pool), Origin::Feed);
        }
        w.put(write(key(5), OTHER, 10), Some(Role::Pool), Origin::Feed);
        // Keys: 1, 2, 3, 5, 6 (not held), the program, the other.
        let keys = vec![key(1), key(2), key(3), key(5), key(6), PROGRAM, OTHER];
        let writable = vec![true, false, true, true, true, false, false];
        // The program gets 1 (writable), 2 (read only), 5 (another's),
        // 6 (not held); the other program gets 3.
        let t = tx(
            20,
            keys,
            writable,
            vec![(5, vec![0, 1, 3, 4]), (6, vec![2])],
        );
        let mut lost = Lost::default();
        let mut r = Report::default();
        lost.transaction(&t, t.slot, &store, &f, &mut r);
        assert_eq!(lost.expected.iter().collect::<Vec<_>>(), [&(key(1), 20)]);
        lost.transaction(&t, t.slot, &store, &config, &mut r);
        assert_eq!(lost.expected.len(), 1, "a config is never expected");
        let failed = TxSeen { ok: false, ..t };
        lost.transaction(&failed, failed.slot, &store, &f, &mut r);
        assert_eq!(lost.expected.len(), 1);
    }

    /// **The check never stops when full.** A hundred thousand
    /// expectations through a queue of a thousand: the newest are judged,
    /// the oldest forgotten and counted (red: a full queue that refuses
    /// the newest).
    #[test]
    fn a_full_queue_forgets_its_oldest_and_judges_the_newest() {
        let store = store();
        let mut w = store.writer().unwrap();
        for n in 0..100u16 {
            w.put(write(key(n), PROGRAM, 1), Some(Role::Pool), Origin::Feed);
        }
        let mut lost = Lost::new(1_000);
        let mut r = Report::default();
        for n in 0..100_000u64 {
            lost.expect(key((n % 100) as u16), 2 + n / 1_000, &mut r);
        }
        assert_eq!((r.lost_expected, r.lost_forgotten), (100_000, 99_000));
        // The newest thousand, of slot 101: all missed by the store's 1.
        w.slot(&SlotSeen {
            slot: 101 + DELAY,
            parent: None,
            status: SlotStatus::Processed,
        });
        lost.judge(store.head(), &store, &mut r);
        assert_eq!(r.lost_missed, 1_000);
        assert_eq!(lost.backlog(), 100);
        assert!(lost.wanted.values().all(|w| w.slot == 101));
    }

    /// **A lost account is asked again until read at or past
    /// its write, none lost**: a failed read asks again at once, a read
    /// below the write [`EVERY`] slots later; one read past it is done
    /// (red: the first error drops the keys).
    #[test]
    fn a_lost_account_is_asked_again_until_read_past_its_write() {
        let store = store();
        let mut w = store.writer().unwrap();
        w.put(write(key(1), PROGRAM, 10), Some(Role::Pool), Origin::Feed);
        w.put(write(key(2), PROGRAM, 10), Some(Role::Pool), Origin::Feed);
        let mut lost = Lost::default();
        let mut r = Report::default();
        lost.expect(key(1), 20, &mut r);
        lost.expect(key(2), 20, &mut r);
        // Not due before 64 slots.
        lost.judge(20 + DELAY - 1, &store, &mut r);
        assert_eq!(lost.backlog(), 0);
        let h = 20 + DELAY;
        lost.judge(h, &store, &mut r);
        let asked = lost.next(h, &store, 100, &mut r);
        assert_eq!(asked, [key(1), key(2)]);
        assert!(lost.next(h, &store, 100, &mut r).is_empty(), "asked once");
        // The read fails: asked again at once.
        lost.failed(&asked);
        assert_eq!(lost.next(h, &store, 100, &mut r), [key(1), key(2)]);
        // Read below the write, and past it.
        lost.read(&key(1), 15, h, &mut r);
        lost.read(&key(2), 90, h, &mut r);
        assert_eq!(lost.backlog(), 1);
        assert!(lost.next(h + EVERY - 1, &store, 100, &mut r).is_empty());
        assert_eq!(lost.next(h + EVERY, &store, 100, &mut r), [key(1)]);
        // Written by the feed meanwhile: no read.
        w.put(write(key(1), PROGRAM, 25), Some(Role::Pool), Origin::Feed);
        lost.failed(&[key(1)]);
        assert!(lost.next(h + EVERY, &store, 100, &mut r).is_empty());
        assert_eq!(lost.backlog(), 0);
        // A second miss within 75 slots of its last read is not asked.
        lost.expect(key(2), 30, &mut r);
        lost.judge(30 + DELAY, &store, &mut r);
        assert_eq!(r.lost_missed, 3);
        assert!(lost.next(30 + DELAY, &store, 100, &mut r).is_empty());
    }

    /// **Two misses of one account within [`EVERY`] slots: the second is
    /// read once they passed**, never dropped: a write at 20 lost, asked
    /// at 84 and read at 85; a write at 90 lost too, judged at 154 within
    /// the window, is asked at 159 for its own slot (red: the second miss
    /// dropped as the account was asked lately).
    #[test]
    fn a_second_miss_within_the_window_is_read_once_it_passed() {
        let store = store();
        let mut w = store.writer().unwrap();
        w.put(write(key(1), PROGRAM, 10), Some(Role::Pool), Origin::Feed);
        let mut lost = Lost::default();
        let mut r = Report::default();
        lost.expect(key(1), 20, &mut r);
        lost.judge(84, &store, &mut r);
        assert_eq!(lost.next(84, &store, 100, &mut r), [key(1)]);
        w.put(write(key(1), PROGRAM, 85), Some(Role::Pool), Origin::Read);
        lost.read(&key(1), 85, 84, &mut r);
        assert_eq!(lost.backlog(), 0);
        lost.expect(key(1), 90, &mut r);
        lost.judge(154, &store, &mut r);
        assert_eq!(r.lost_missed, 2);
        assert!(
            lost.next(158, &store, 100, &mut r).is_empty(),
            "not within the window"
        );
        assert_eq!(lost.next(159, &store, 100, &mut r), [key(1)]);
        lost.read(&key(1), 160, 159, &mut r);
        assert_eq!((lost.backlog(), r.lost_read), (0, 2));
    }
}
