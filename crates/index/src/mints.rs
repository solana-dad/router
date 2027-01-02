//! **What the index asks of the mints and the accounts it cannot read.**
//!
//! A mint is what [`MintInfo`] says of it: its token program, decimals,
//! both schedules of its transfer fee and what can stop its transfers,
//! read live from its account and published at each boundary it is
//! written; a mint not held fails closed (no route moves it).
//!
//! The index reads nothing from the node. What it needs read it asks for
//! ([`Index::fetch`]), each once while it waits: a pool's mint not held
//! when the pool is opened (a pool missing one of its mints), what a pool
//! a coin derives misses, and the pools a coin derives that are not held
//! when one of them stops (its successor, followed before the migration
//! lands). A caller reads them and posts what it read to the writer's
//! loop: the router's reader behind the requests takes a share of them
//! at a time ([`Index::fetch_some`]).
//!
//! **Each ask carries the slot of the write that made it** ([`ReadAsk`]):
//! the slot of the pool's own account that names the key, or of the
//! write that stopped a pool for its successors. The key was on chain
//! there (a pool's mint is made before the pool is), so a node that
//! answers it not on chain at an older slot is behind the feed, and its
//! answer is no absence: the reader asks again, and keeps only an
//! absence read at that slot or past it.
//!
//! **Guarded mints** ([`Index::guarded`]) are those whose account can
//! change what a route through them does at any moment: under Token-2022,
//! a transfer fee, a pause or a hook, new accounts frozen, or an authority
//! that can freeze. A router follows their accounts by key, as many as the
//! provider takes, those of most pools first.
//!
//! [`MintInfo`]: dad_search::market::MintInfo

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use dad_search::market::{Market, MintId};
use dad_token::address::TOKEN_2022_PROGRAM;
use dad_venue::{Accounts, Address};

use crate::api::Index;

/// **The most accounts the index asks to be read at once**: past it, the
/// oldest ask goes, counted ([`Index::fetch_dropped`]).
pub const ASKED: usize = 4_096;

/// Where the freeze authority of a mint's account is: an option of four
/// bytes, then the key.
const FREEZE_AUTHORITY: usize = 46;

/// **An account the index asks to be read**, with the slot of the write
/// that asked for it, as [`Index::fetch_some`] takes it, and what its
/// reads did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadAsk {
    pub key: Address,
    /// The slot of the write that made it wanted: an answer not on chain
    /// below it is no absence.
    pub slot: u64,
    /// Its reads that failed in a row, the caller's to count.
    pub failed: u32,
    /// The takes it is to sit out before it is read again, the caller's
    /// backoff.
    pub wait: u32,
    /// Whether a pool with no state waits for it to be opened: its account
    /// names no mint, so no search reaches it to name what it misses.
    pub opens: bool,
}

impl ReadAsk {
    /// `key`, asked by a write at `slot`, never read.
    pub fn new(key: Address, slot: u64) -> ReadAsk {
        ReadAsk {
            key,
            slot,
            failed: 0,
            wait: 0,
            opens: false,
        }
    }
}

/// **The accounts the index asks to be read**, until a caller takes them.
#[derive(Default)]
pub(crate) struct Asked {
    keys: Mutex<Vec<ReadAsk>>,
    dropped: AtomicU64,
    /// Accounts wanted in no unit now, as the writer last said.
    pub(crate) waiting: AtomicU64,
    /// Accounts wanted in no unit let go, the least lately asked, past
    /// [`crate::open::ALONE`].
    pub(crate) forgotten: AtomicU64,
}

impl Asked {
    /// Asks for `keys`, each once while it waits: one asked already keeps
    /// the earlier slot of the two (the key was on chain at both, and a
    /// pool written every slot does not raise it), and the longer backoff.
    pub(crate) fn extend(&self, keys: impl IntoIterator<Item = ReadAsk>) {
        let mut asked = self.keys.lock().unwrap_or_else(PoisonError::into_inner);
        for ask in keys {
            match asked.iter_mut().find(|a| a.key == ask.key) {
                Some(a) => {
                    a.slot = a.slot.min(ask.slot);
                    a.failed = a.failed.max(ask.failed);
                    a.wait = a.wait.max(ask.wait);
                    a.opens |= ask.opens;
                }
                None => asked.push(ask),
            }
        }
        if asked.len() > ASKED {
            let over = asked.len() - ASKED;
            asked.drain(..over);
            self.dropped.fetch_add(over as u64, Ordering::Relaxed);
        }
    }
}

impl Index {
    /// **The accounts the index asks to be read**, taken into `out` in the
    /// order they were asked: the mint of a pool missing it when the pool
    /// is opened, an account a pool a coin derives misses, and, when such
    /// a pool stops, the other pools its coin derives that are not held.
    /// The index reads nothing from the node: a caller reads them, one
    /// round, and posts what it read ([`dad_ingest::Ask::Read`]); one not
    /// on chain at the slot of its ask or past it is its absence. The keys
    /// alone: [`Index::fetch_some`] takes them with their slots.
    pub fn fetch(&self, out: &mut Vec<Address>) {
        out.clear();
        let mut asked = self
            .asked
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        out.extend(asked.drain(..).map(|a| a.key));
    }

    /// **At most `most` of the accounts the index asks to be read**, the
    /// oldest first, each with the slot of its ask, taken into `out` as
    /// [`Index::fetch`] takes them all: the others wait for the next take.
    pub fn fetch_some(&self, most: usize, out: &mut Vec<ReadAsk>) {
        out.clear();
        let mut asked = self
            .asked
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let n = most.min(asked.len());
        out.extend(asked.drain(..n));
    }

    /// **Asks again for `keys`**, taken and not read (the read failed, had
    /// no room, or answered not on chain below the ask's slot), as the
    /// caller hands them back: each once while it waits, after those asked
    /// already, within [`ASKED`].
    pub fn fetch_again(&self, keys: &[ReadAsk]) {
        self.asked.extend(keys.iter().copied());
    }

    /// **Whether the index asks for `key` to be read now**: it waits for
    /// a caller to take it.
    pub fn fetch_asked(&self, key: &Address) -> bool {
        self.asked
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .any(|a| a.key == *key)
    }

    /// How many accounts the index asks to be read now.
    pub fn fetch_waiting(&self) -> usize {
        self.asked
            .keys
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .len()
    }

    /// The asks let go unread, the oldest first, past [`ASKED`].
    pub fn fetch_dropped(&self) -> u64 {
        self.asked.dropped.load(Ordering::Relaxed)
    }

    /// **The guarded mints** the index holds, written into `out`: those
    /// whose account can change what a route through them does at any
    /// moment, under Token-2022 a transfer fee, a pause or a hook, new
    /// accounts frozen, or an authority that can freeze. A router follows
    /// their accounts by key, as many as its provider takes: the mints of
    /// most pools first, ties in the order of their addresses.
    pub fn guarded(&self, out: &mut Vec<Address>) {
        out.clear();
        let mut found: Vec<(usize, Address)> = Vec::new();
        let count = self.mint_count.load(Ordering::Acquire);
        for at in 0..count {
            let Some(row) = self.mints.get(at) else {
                continue;
            };
            let Some(&key) = row.key.get() else {
                continue;
            };
            let guarded = row.info.with(|info| {
                info.and_then(|info| info.mint.as_ref().ok())
                    .is_some_and(|mint| {
                        mint.program == TOKEN_2022_PROGRAM
                            && (mint.transfer_fee.is_some()
                                || mint.guards.guarded
                                || mint.guards.frozen_by_default
                                || self.freezes(&key))
                    })
            });
            if guarded {
                found.push((self.degree(MintId(at)), key));
            }
        }
        found.sort_by(|(x, a), (y, b)| y.cmp(x).then_with(|| a.cmp(b)));
        out.extend(found.into_iter().map(|(_, key)| key));
    }

    /// Whether the mint at `key`, as the store holds it, has an authority
    /// that can freeze its accounts.
    fn freezes(&self, key: &Address) -> bool {
        self.reads.store.data(key).is_ok_and(|data| {
            data.get(FREEZE_AUTHORITY..FREEZE_AUTHORITY + 4)
                .is_some_and(|tag| tag != [0, 0, 0, 0])
        })
    }
}
