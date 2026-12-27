//! **Lost writes**: a write a transaction made that never reached the
//! store.
//!
//! For every successful transaction, each account it passed writable to
//! an instruction of the program that owns it, held by the store and
//! claimed by a venue in a role other than a config (a config its swaps
//! never write), is **expected** at the transaction's slot. [`DELAY`]
//! slots later, an account the store still holds below that slot missed
//! the write: it is read alone, about once every [`EVERY`] slots, with
//! no hole made and nothing else read. A read below the write is no
//! answer: it is asked again [`EVERY`] slots later; a read that failed is
//! asked again at once. None is dropped.
//!
//! **Most of them lost nothing**: an account passed writable and left as it
//! was (a tick array not crossed, a bitmap) is written by no feed, and only
//! a read tells it from a write lost. So those to read are gathered (an aged
//! mint, below, apart: it is read at once): a call
//! leaves once one of them has waited [`GATHER`] slots, with every other due
//! by then, or as soon as it is full. The wait is taken out of [`DELAY`] and
//! [`EVERY`], and a write lost is found no later for it. An account read
//! unchanged many times is read as often as any: one read less often would
//! hide a write lost on it for as long.
//!
//! The expectations wait in a queue of [`EXPECTED`]: full, it forgets its
//! oldest, counted, and the newest are judged.
//!
//! **A mint the store holds older than [`MINT_AGE`] slots**, whose tokens
//! a transaction of the feed moved, is read again the same way, at most
//! once every [`EVERY`] slots: no feed streams every mint, and a supply
//! moves in transactions the feed does not stream (a holder's burn of its dust, a
//! tool that burns and closes accounts), which the supplies the feed's
//! own transactions move never show. Where a market cap picks a pool's
//! fees, a supply held from before such a burn priced the pool on a
//! cheaper row than the program charged. A feed that streams every mint
//! ([`mint_filters`], [`crate::Queue::mints`]) brings each such burn as
//! a write of the mint, and none is read again so.

use std::collections::{BTreeMap, VecDeque};

use dad_source::{AccountWrite, OwnerFilter, TxSeen, WriteOrder};
use dad_store::{Address, Got, Role, Store};
use dad_token::address::{is_token_program, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::mint::supply;
use dad_token::mint::MINT_LEN;

use crate::api::{Follower, Report};

/// **The expectations held at most**: past it the oldest is forgotten. Some
/// 800 come a second, and more in a burst: five times what [`DELAY`] slots
/// of 0.4 s bring, 3 MB in all.
pub const EXPECTED: usize = 65_536;

/// **How many slots after its transaction a write is judged**: over three
/// times what an honest feed takes to stream it. With [`GATHER`], 64: the
/// slots after which a write lost is read at the latest.
pub const DELAY: u64 = 56;

/// **The most slots an account due waits for others to be read with.**
pub const GATHER: u64 = 8;

/// **The most slots between two reads of one lost account**, and
/// [`GATHER`] fewer the least: it goes with a call that leaves in them.
pub const EVERY: u64 = 75;

/// When an account asked at `at` may be asked again.
const fn again(at: u64) -> u64 {
    at.saturating_add(EVERY - GATHER)
}

/// **How old, in slots, a mint a transaction names may be held** before
/// it is read again: about five minutes.
pub const MINT_AGE: u64 = 750;

/// Where a mint says it is initialized, `1`: before its extensions, of
/// either token program.
const MINT_INITIALIZED_AT: u16 = 45;
/// Where a Token-2022 account with extensions says what it is: `1`, a
/// mint (a token account says `2`).
const ACCOUNT_TYPE_AT: u16 = 165;

/// **Every mint of the two token programs, as a feed is asked for them**,
/// where it takes each filter as it is ([`crate::Queue::mints`]): a mint
/// of either program with no extensions, 82 bytes and initialized, and a
/// Token-2022 mint with extensions, by its account type. Each compares
/// bytes, which a provider can ask upstream: by its length alone a
/// filter is its owner's every account there, the token accounts too. The
/// byte 45 of a token account is one of its owner's: the one in 256 a
/// provider may pass upstream is not 82 bytes long.
pub fn mint_filters() -> [OwnerFilter; 3] {
    let plain = |owner| OwnerFilter {
        owner,
        prefix: Vec::new(),
        len: Some(MINT_LEN as u32),
        at: Some((MINT_INITIALIZED_AT, vec![1])),
    };
    [
        plain(TOKEN_PROGRAM),
        plain(TOKEN_2022_PROGRAM),
        OwnerFilter {
            owner: TOKEN_2022_PROGRAM,
            prefix: Vec::new(),
            len: None,
            at: Some((ACCOUNT_TYPE_AT, vec![1])),
        },
    ]
}

/// The first byte of a token program's `TransferChecked`.
const TRANSFER_CHECKED: u8 = 12;

/// A lost account to read: the slot it must be read at or past, the
/// head from which it may be asked ([`GATHER`] slots on, it must), and
/// whether a write was judged missed
/// (an aged mint is not: no slot names its write).
#[derive(Debug, Clone, Copy)]
struct Wanted {
    slot: u64,
    from: u64,
    missed: bool,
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
    /// The feed streams every mint ([`mint_filters`]): none held long is
    /// read again.
    pub mints_streamed: bool,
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
            mints_streamed: false,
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
        if !self.mints_streamed {
            self.aged_mints(tx, slot, store, r);
        }
    }

    /// **The mints `tx` moved tokens of that the store holds older than
    /// [`MINT_AGE`]**, wanted past the slot held and read at once, but one asked
    /// within [`EVERY`] slots or already wanted. A mint is the one a
    /// token program's `TransferChecked` names, second among its
    /// accounts: the transfers of a trade on a venue name their mints so.
    fn aged_mints(&mut self, tx: &TxSeen, slot: u64, store: &Store, r: &mut Report) {
        let mints = tx.instructions.iter().filter_map(|ix| {
            let program = tx.keys.get(usize::from(ix.program))?;
            if !is_token_program(program) || ix.data.first() != Some(&TRANSFER_CHECKED) {
                return None;
            }
            tx.keys.get(usize::from(*ix.accounts.get(1)?))
        });
        for key in mints {
            if self.wanted.contains_key(key) || self.asked.contains_key(key) {
                continue;
            }
            let Got::Present(account, held, _) = store.get(key) else {
                continue;
            };
            if held.saturating_add(MINT_AGE) > slot
                || !is_token_program(&account.owner)
                || supply(&account.data).is_err()
            {
                continue;
            }
            // Any read past the slot held answers it: one at the
            // transaction's slot would wait on a node a slot or two behind
            // the feed, and keep the backlog from ever emptying.
            self.wanted.insert(
                *key,
                Wanted {
                    slot: held.saturating_add(1),
                    from: 0,
                    missed: false,
                },
            );
            r.lost_aged_mints += 1;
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
            // Due since [`DELAY`] slots after its write, however late it is
            // judged; asked within [`EVERY`] slots, asked again once they
            // passed, for the later write too.
            let due = slot.saturating_add(DELAY);
            let from = self.asked.get(&key).map_or(due, |at| again(*at));
            let wanted = self.wanted.entry(key).or_insert(Wanted {
                slot,
                from,
                missed: true,
            });
            wanted.slot = wanted.slot.max(slot);
            wanted.missed = true;
        }
    }

    /// **Whether `most` accounts are due at `head`**: a full call.
    pub fn full(&self, head: u64, most: usize) -> bool {
        let due = self.wanted.values().filter(|wanted| wanted.from <= head);
        due.take(most).count() == most
    }

    /// **Whether an account due has waited [`GATHER`] slots at `head`**, or
    /// its read failed: a call leaves with what is due.
    pub fn waited(&self, head: u64) -> bool {
        let by = |wanted: &Wanted| wanted.from.saturating_add(GATHER);
        self.wanted.values().any(|wanted| by(wanted) <= head)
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

    /// `key` was read at `slot`: at or past its write, done (`true`); below
    /// it, asked again [`EVERY`] slots on at the latest.
    pub fn read(&mut self, key: &Address, slot: u64, head: u64, r: &mut Report) -> bool {
        let Some(wanted) = self.wanted.get_mut(key) else {
            return false;
        };
        if slot >= wanted.slot {
            self.wanted.remove(key);
            r.lost_read += 1;
            true
        } else {
            wanted.from = again(head);
            false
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

    /// **The least slot of a write judged missed and not read yet**: a
    /// restart that resumes below it reads it again, by the block that
    /// wrote it. An aged mint names no such slot, and is wanted again after
    /// a restart as before it, at the next transaction that moves it.
    pub fn missed_from(&self) -> Option<u64> {
        self.wanted
            .values()
            .filter(|w| w.missed)
            .map(|w| w.slot)
            .min()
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
            signers: None,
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

    /// **A mint a transaction moved tokens of, held older than
    /// [`MINT_AGE`], is read again**, once: not one held since, not a token
    /// account, not an account of another program shaped as a mint, not
    /// one another program is passed; asked, it is not
    /// wanted again by the next transaction (red: a mint is read once,
    /// whatever burnt it since).
    #[test]
    fn a_mint_held_too_long_is_read_again_when_a_transaction_names_it() {
        use dad_token::address::TOKEN_PROGRAM;
        let store = store();
        let mut w = store.writer().unwrap();
        let mint = |n: u16, owner: Address, slot: u64| {
            let mut d = vec![0u8; 82];
            d[36..44].copy_from_slice(&1_000u64.to_le_bytes());
            d[44] = 6;
            d[45] = 1;
            AccountWrite {
                data: d.into(),
                ..write(key(n), owner, slot)
            }
        };
        let now = 10 + MINT_AGE;
        w.put(mint(1, TOKEN_PROGRAM, 10), Some(Role::Pool), Origin::Feed);
        w.put(
            mint(2, TOKEN_PROGRAM, now - 1),
            Some(Role::Pool),
            Origin::Feed,
        );
        w.put(
            write(key(3), TOKEN_PROGRAM, 10),
            Some(Role::Pool),
            Origin::Feed,
        );
        w.put(mint(4, PROGRAM, 10), Some(Role::Pool), Origin::Feed);
        // A token program moves tokens of 1, 2, 3, 4 and 5 (not held), and
        // another program is passed 1 as a mint would be.
        let keys = vec![key(1), key(2), key(3), key(4), key(5), TOKEN_PROGRAM, OTHER];
        let checked = |m: u8| (5, vec![0, m, 0, 0]);
        let mut t = tx(
            now,
            keys,
            vec![false; 7],
            vec![
                checked(0),
                checked(1),
                checked(2),
                checked(3),
                checked(4),
                (6, vec![0, 0]),
            ],
        );
        for ix in &mut t.instructions[..5] {
            ix.data = vec![TRANSFER_CHECKED];
        }
        t.instructions[5].data = vec![TRANSFER_CHECKED];
        let f = Recorder::new();
        let mut lost = Lost::default();
        let mut r = Report::default();
        lost.transaction(&t, t.slot, &store, &f, &mut r);
        assert_eq!(r.lost_aged_mints, 1);
        assert_eq!(lost.next(now, &store, 100, &mut r), [key(1)]);
        lost.transaction(&t, t.slot, &store, &f, &mut r);
        assert_eq!(r.lost_aged_mints, 1, "asked, not wanted again");
        assert!(lost.next(now, &store, 100, &mut r).is_empty());
    }

    /// **A feed that streams every mint reads none held long again**, and
    /// its filters take every mint of both programs and no token account:
    /// a mint of 82 bytes initialized, of either program, and a Token-2022
    /// mint with extensions; not one uninitialized, nor a token account of
    /// either program, its byte 45 one. Red: the mint read again though the
    /// feed brings its writes; a token account taken.
    #[test]
    fn a_feed_that_streams_every_mint_reads_none_again_and_takes_no_token_account() {
        use dad_token::address::TOKEN_PROGRAM;
        let filters = mint_filters();
        let takes = |owner: Address, data: &[u8]| filters.iter().any(|f| f.takes(&owner, data));
        let mut plain = vec![0u8; 82];
        plain[45] = 1;
        assert!(takes(TOKEN_PROGRAM, &plain));
        assert!(takes(TOKEN_2022_PROGRAM, &plain));
        let mut unset = plain.clone();
        unset[45] = 0;
        assert!(!takes(TOKEN_PROGRAM, &unset), "not initialized");
        let mut extended = vec![0u8; 234];
        extended[45] = 1;
        extended[165] = 1;
        assert!(takes(TOKEN_2022_PROGRAM, &extended));
        assert!(!takes(TOKEN_PROGRAM, &extended));
        let mut account = vec![0u8; 165];
        account[45] = 1;
        assert!(!takes(TOKEN_PROGRAM, &account));
        assert!(!takes(TOKEN_2022_PROGRAM, &account));
        let mut account = vec![0u8; 182];
        account[45] = 1;
        account[165] = 2;
        assert!(!takes(TOKEN_2022_PROGRAM, &account));

        let store = store();
        let mut w = store.writer().unwrap();
        let mut d = vec![0u8; 82];
        d[36..44].copy_from_slice(&1_000u64.to_le_bytes());
        d[44] = 6;
        d[45] = 1;
        w.put(
            AccountWrite {
                data: d.into(),
                ..write(key(1), TOKEN_PROGRAM, 10)
            },
            Some(Role::Pool),
            Origin::Feed,
        );
        let now = 10 + MINT_AGE;
        let mut t = tx(
            now,
            vec![key(1), TOKEN_PROGRAM],
            vec![false; 2],
            vec![(1, vec![0, 0, 0, 0])],
        );
        t.instructions[0].data = vec![TRANSFER_CHECKED];
        let f = Recorder::new();
        let mut r = Report::default();
        let mut lost = Lost::default();
        lost.transaction(&t, t.slot, &store, &f, &mut r);
        assert_eq!(
            r.lost_aged_mints, 1,
            "read again where the feed streams none"
        );
        let mut lost = Lost {
            mints_streamed: true,
            ..Lost::default()
        };
        let mut r = Report::default();
        lost.transaction(&t, t.slot, &store, &f, &mut r);
        assert_eq!(r.lost_aged_mints, 0);
        assert!(lost.next(now, &store, 100, &mut r).is_empty());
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
        // Not due before its delay.
        lost.judge(20 + DELAY - 1, &store, &mut r);
        assert_eq!(lost.backlog(), 0);
        let h = 20 + DELAY;
        lost.judge(h, &store, &mut r);
        assert!(!lost.waited(h + GATHER - 1) && lost.waited(h + GATHER));
        assert!(lost.full(h, 2) && !lost.full(h, 3));
        let asked = lost.next(h, &store, 100, &mut r);
        assert_eq!(asked, [key(1), key(2)]);
        assert!(lost.next(h, &store, 100, &mut r).is_empty(), "asked once");
        // The read fails: asked again at once.
        lost.failed(&asked);
        assert!(lost.waited(h));
        assert_eq!(lost.next(h, &store, 100, &mut r), [key(1), key(2)]);
        // Read below the write, and past it.
        lost.read(&key(1), 15, h, &mut r);
        lost.read(&key(2), 90, h, &mut r);
        assert_eq!(lost.backlog(), 1);
        let next = h + EVERY - GATHER;
        assert!(lost.next(next - 1, &store, 100, &mut r).is_empty());
        assert!(!lost.waited(h + EVERY - 1) && lost.waited(h + EVERY));
        assert_eq!(lost.next(next, &store, 100, &mut r), [key(1)]);
        // Told late, its delay long passed: it waits for no other.
        let mut late = Lost::default();
        late.expect(key(2), 20, &mut Report::default());
        late.judge(20 + DELAY + GATHER, &store, &mut Report::default());
        assert!(late.waited(20 + DELAY + GATHER));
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

    /// **The least slot of a write judged missed and not read yet** is
    /// named, for a restart to resume below it; an aged mint names none
    /// (red: no slot named, or an aged mint's, held from long ago, which
    /// would keep every restart reading everything again).
    #[test]
    fn the_least_missed_write_not_read_is_named_and_an_aged_mint_is_not() {
        let store = store();
        let mut w = store.writer().unwrap();
        for n in 1..=3 {
            w.put(write(key(n), PROGRAM, 10), Some(Role::Pool), Origin::Feed);
        }
        let mut lost = Lost::default();
        let mut r = Report::default();
        lost.wanted.insert(
            key(3),
            Wanted {
                slot: 11,
                from: 0,
                missed: false,
            },
        );
        assert_eq!(lost.missed_from(), None);
        lost.expect(key(1), 30, &mut r);
        lost.expect(key(2), 20, &mut r);
        let h = 30 + DELAY;
        lost.judge(h, &store, &mut r);
        assert_eq!(lost.missed_from(), Some(20));
        lost.read(&key(2), 25, h, &mut r);
        assert_eq!(lost.missed_from(), Some(30));
        lost.read(&key(1), 40, h, &mut r);
        assert_eq!(lost.missed_from(), None);
    }

    /// **Two misses of one account within [`EVERY`] slots: the second is
    /// read once they passed**, never dropped: a write at 20 lost, asked
    /// at 84 and read at 85; a write at 90 lost too, judged at 146 within
    /// the window, is asked from 151 on, by 159, for its own slot (red: the second miss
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
        lost.judge(146, &store, &mut r);
        assert_eq!(r.lost_missed, 2);
        assert!(
            lost.next(150, &store, 100, &mut r).is_empty(),
            "not within the window"
        );
        assert_eq!(lost.next(151, &store, 100, &mut r), [key(1)]);
        lost.read(&key(1), 160, 151, &mut r);
        assert_eq!((lost.backlog(), r.lost_read), (0, 2));
    }
}
