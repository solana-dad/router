//! **The accounts many pools read**, each published in a cell of its own
//! and read live by every state that holds it: a mint (whose cell is
//! also what is known of the mint), a venue's config, a sysvar, an
//! account a pool's module says many pools share ([`Pool::shared`]: a
//! vault a program keeps for every pool of a mint).
//!
//! A write of one never republishes the pools that read it: it is read
//! again from the store at the next boundary and its cell replaced. Only
//! where it comes or goes (held, absent, not held) are its readers
//! opened again: a mint's listed pools, and the pools that hold another
//! such account in their list ([`Shared::binders`]). The pools that miss
//! it are found that way, with no bound on how many wait.
//!
//! What a cell held before the boundary that read it again is kept while
//! the boundary publishes ([`Shared::before`]): the copy a transaction
//! found, for the self-check to judge a fill of a pool that reads a shared
//! account on ([`crate::before`]).

use std::collections::{BTreeMap, BTreeSet};
use std::mem::discriminant;
use std::ops::Bound;
use std::sync::Arc;

use dad_ingest::AccountWrite;
use dad_search::market::{MintId, PoolId};
use dad_store::{Got, Store};
#[cfg(doc)]
use dad_venue::Pool;
use dad_venue::{Account, Accounts, Address, Held};

use crate::moment::{moves, ACCOUNT, PAYS};
use crate::state::{Live, Reads};

/// What the live account of a read is.
pub(crate) fn live_of(got: &Got) -> Live {
    match got {
        Got::Present(account, slot, _) => Live {
            held: Held::Present(account.clone()),
            slot: *slot,
            since: *slot,
            came: *slot,
        },
        Got::Absent(slot) => Live {
            held: Held::Absent,
            slot: *slot,
            since: *slot,
            came: *slot,
        },
        Got::NotHeld => Live::NOT_HELD,
    }
}

/// **One account, as a source of accounts**: what a mint is read from.
pub(crate) struct One<'a> {
    pub(crate) key: &'a Address,
    pub(crate) live: &'a Live,
}

impl Accounts for One<'_> {
    fn get(&self, key: &Address) -> Held {
        if key == self.key {
            self.live.held.clone()
        } else {
            Held::NotHeld
        }
    }
}

/// **The writer's side of the live cells.**
#[derive(Default)]
pub(crate) struct Shared {
    /// Each account's cell, by address.
    pub(crate) ids: BTreeMap<Address, u32>,
    /// Each cell's account, and the mint it is where it is one.
    pub(crate) keys: Vec<(Address, Option<MintId>)>,
    /// The pools that hold a live account that is not a mint of theirs.
    pub(crate) binders: BTreeSet<(u32, PoolId)>,
    /// The cells to read again at the next boundary.
    pub(crate) touched: BTreeSet<u32>,
    /// The cells a pool reads as an account many pools share
    /// ([`Pool::shared`]), but its mints: their writes are remembered for
    /// the self-check ([`crate::before`]).
    pub(crate) declared: BTreeSet<u32>,
    /// The cells every pool that reads them so only pays into
    /// ([`Pool::paid`]): their balance moves nothing, and their writes are
    /// not remembered. One that a pool reads otherwise leaves for good.
    pub(crate) paid: BTreeSet<u32>,
    /// What each cell read again at this boundary held before it, until
    /// its publishes are done.
    pub(crate) was: Vec<(u32, Option<Arc<Live>>)>,
}

/// **A cell read again** ([`Shared::refresh`]).
pub(crate) struct Refreshed {
    pub(crate) id: u32,
    /// The mint it is, where it is one.
    pub(crate) mint: Option<MintId>,
    /// Whether its account was held, absent or not held, and is no more.
    pub(crate) came_or_went: bool,
    /// Whether what its pools pay may have moved with it
    /// ([`crate::moment::PAYS`]).
    pub(crate) pays: bool,
}

impl Shared {
    /// **The cell of `key`**, made from `got` where it has none.
    pub(crate) fn id(&mut self, reads: &Reads, key: Address, got: &Got) -> u32 {
        if let Some(&id) = self.ids.get(&key) {
            return id;
        }
        let id = self.keys.len() as u32;
        self.ids.insert(key, id);
        self.keys.push((key, None));
        reads.live.reserve(id + 1);
        if let Some(cell) = reads.live.get(id) {
            cell.at.replace(Some(Arc::new(live_of(got))));
        }
        id
    }

    /// **A pool reads the cell `id` as one many share**, and only pays into
    /// it where `paid`.
    pub(crate) fn declare(&mut self, id: u32, paid: bool) {
        if !paid {
            self.paid.remove(&id);
            self.declared.insert(id);
        } else if !self.declared.contains(&id) {
            self.paid.insert(id);
        }
    }

    /// **Whether the writes of the cell `id` are remembered** for the
    /// self-check ([`crate::before`]): a mint's, and one a pool reads as
    /// shared ([`Shared::declared`]).
    pub(crate) fn logged(&self, id: u32) -> bool {
        self.keys.get(id as usize).is_some_and(|k| k.1.is_some()) || self.declared.contains(&id)
    }

    /// **The cell the write `write` moves**, where its writes are
    /// remembered ([`Shared::logged`]). One written already since the last
    /// boundary is moved whatever the write says: the cell is not what that
    /// write left.
    pub(crate) fn moved(&self, reads: &Reads, write: &AccountWrite) -> Option<u32> {
        let id = *self.ids.get(&write.key)?;
        if !self.logged(id) {
            return None;
        }
        let mint = self.keys.get(id as usize)?.1.is_some();
        let account = Account {
            data: write.data.clone(),
            owner: write.owner,
            lamports: write.lamports,
        };
        let now = Live {
            held: Held::Present(account),
            slot: write.slot,
            since: write.slot,
            came: write.slot,
        };
        let moved = || {
            let cell = reads.live.get(id)?;
            cell.at
                .with(|was| moves(was, &now, mint, self.paid.contains(&id)))
        };
        (self.touched.contains(&id) || moved().is_some()).then_some(id)
    }

    /// **What the cell `id` held before this boundary read it again**,
    /// where it did; `None` where it did not, and the cell holds it still.
    pub(crate) fn before(&self, id: u32) -> Option<Live> {
        let (_, was) = self.was.iter().find(|(at, _)| *at == id)?;
        Some(was.as_deref().cloned().unwrap_or(Live::NOT_HELD))
    }

    /// The account at `key` was written, or may have gone: its cell is
    /// read again at the next boundary.
    pub(crate) fn touch(&mut self, key: &Address) {
        if let Some(&id) = self.ids.get(key) {
            self.touched.insert(id);
        }
    }

    /// **Reads every touched cell again** from `store`: each, with the mint
    /// it is where it is one, whether its account came or went, and whether
    /// what its pools pay may have moved, a supply alone counting where its
    /// mint is not `busy`. What each held before is kept until the next
    /// boundary ([`Shared::before`]).
    pub(crate) fn refresh(
        &mut self,
        reads: &Reads,
        store: &Store,
        busy: impl Fn(MintId) -> bool,
    ) -> Vec<Refreshed> {
        let mut read = Vec::with_capacity(self.touched.len());
        self.was.clear();
        for id in std::mem::take(&mut self.touched) {
            let Some(&(key, mint)) = self.keys.get(id as usize) else {
                continue;
            };
            let Some(cell) = reads.live.get(id) else {
                continue;
            };
            let mut now = live_of(&store.get(&key));
            // Numbered before it is replaced ([`crate::moment`]).
            let moves = cell.at.with(|was| {
                let moves = moves(was, &now, mint.is_some(), self.paid.contains(&id));
                if let (None, Some(was)) = (moves, was) {
                    now.since = was.since;
                }
                if let Some(was) =
                    was.filter(|was| discriminant(&was.held) == discriminant(&now.held))
                {
                    now.came = was.came;
                }
                moves
            });
            let pays = moves == Some(ACCOUNT) || (moves.is_some() && !mint.is_some_and(&busy));
            if let Some(moves) = moves {
                reads.moves(id, moves);
            }
            if pays {
                reads.moves(id, PAYS);
            }
            let was = cell.at.replace(Some(Arc::new(now.clone())));
            if pays {
                reads.moves(id, PAYS);
            }
            let came_or_went = was
                .as_ref()
                .is_none_or(|was| discriminant(&was.held) != discriminant(&now.held));
            self.was.push((id, was));
            read.push(Refreshed {
                id,
                mint,
                came_or_went,
                pays,
            });
        }
        read
    }

    /// The pools that hold the cell `id` and are not of its mint.
    pub(crate) fn binders_of(&self, id: u32) -> impl Iterator<Item = PoolId> + '_ {
        self.binders_from(id, Bound::Unbounded)
    }

    /// The same, from `from` on.
    pub(crate) fn binders_from(
        &self,
        id: u32,
        from: Bound<PoolId>,
    ) -> impl Iterator<Item = PoolId> + '_ {
        let from = match from {
            Bound::Unbounded => Bound::Included((id, PoolId(0))),
            Bound::Included(pool) => Bound::Included((id, pool)),
            Bound::Excluded(pool) => Bound::Excluded((id, pool)),
        };
        self.binders
            .range((from, Bound::Included((id, PoolId(u32::MAX)))))
            .map(|(_, pool)| *pool)
    }
}
