//! **The accounts pools read that changed length.** A module that reads an
//! account at one exact length says so in its watch
//! ([`dad_venue::Watch::len`]). Once the program makes the account longer,
//! no watch claims it any more: its pool is refused, or priced on the new
//! bytes where the module reads them, and either way its module is behind
//! its program. The writer notes the account here and readiness names it.
//!
//! A watch with neither first bytes nor a length claims whatever its
//! program owns, and says nothing of what an account should be: beside one
//! that says a length, the account is held to that one.
//!
//! An account is looked at when it is written, where no watch claims it, it
//! ends a pool or it is near a watch of its venue, and when a pool first
//! wants it: it may have grown before.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use dad_search::market::PoolId;
use dad_store::{Got, Store};
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{Address, Info, Role};

use crate::api::Index;
use crate::apply::Graph;

/// **The most accounts kept at once**: a program that grew has them all
/// grow alike, and a few name it.
pub const OUTGROWN: usize = 64;

/// **An account a pool reads, no longer the length its module's watch
/// says.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Outgrown {
    /// The venue whose watch it was.
    pub venue: &'static str,
    /// The venue's place in the registry.
    place: usize,
    pub account: Address,
    /// The pool that reads it: itself, or one of those that do.
    pub pool: Address,
    /// How long it is.
    pub len: usize,
    /// How long the watch says it is.
    pub watched: usize,
}

/// What the writer noted, by account.
#[derive(Debug, Default)]
pub(crate) struct Noted(Mutex<BTreeMap<Address, Outgrown>>);

impl Noted {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<Address, Outgrown>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// **The length `info` reads an account at, where the account is one of
/// its watches' but for that**: among its watches of pools for a pool's
/// `own` account, among the others for one it reads. None where a watch
/// that says what it is still claims it.
pub(crate) fn length(info: &Info, owner: &Address, data: &[u8], own: bool) -> Option<usize> {
    let mut near = None;
    for w in info.watch {
        let says = w.len.is_some() || !w.prefix.is_empty();
        if !says || (w.role == Role::Pool) != own || w.owner != *owner {
            continue;
        }
        if w.matches(owner, data) {
            return None;
        }
        if data.starts_with(w.prefix) {
            near = near.or(w.len);
        }
    }
    near
}

/// Whether `owner` is a token program: a vault's or a mint's, of no
/// venue's program.
fn of_a_token(owner: &Address) -> bool {
    [TOKEN_PROGRAM, TOKEN_2022_PROGRAM].contains(owner)
}

impl Graph {
    /// **An account written at `key` that is near a watch, or that none
    /// claims**: noted where a pool reads it.
    pub(crate) fn outgrew(&self, index: &Index, key: Address, owner: &Address, data: &[u8]) {
        // Most accounts no watch claims are vaults: not looked up.
        if of_a_token(owner) {
            return;
        }
        let own = self.pool_ids.get(&key).copied();
        let reads = || {
            let held = self
                .readers
                .range((key, PoolId(0))..=(key, PoolId(u32::MAX)))
                .map(|(_, id)| *id)
                .next();
            let live = || {
                let cell = *self.shared.ids.get(&key)?;
                self.shared.binders_of(cell).next()
            };
            held.or_else(live)
        };
        if let Some(id) = own.or_else(reads) {
            self.note(index, id, key, owner, data);
        }
    }

    /// **Notes the account at `key`, which the pool `id` reads or is**,
    /// where it is a watch's of the pool's venue but for its length
    /// ([`length`]).
    pub(crate) fn note(
        &self,
        index: &Index,
        id: PoolId,
        key: Address,
        owner: &Address,
        data: &[u8],
    ) {
        let Some(pool) = self.pools.get(id.0 as usize) else {
            return;
        };
        if data.is_empty() || of_a_token(owner) {
            return;
        }
        let venues = self.registry.venues().iter().enumerate();
        let noted = venues
            .filter(|(place, _)| !pool.known || *place == pool.place)
            .find_map(|(place, venue)| {
                let watched = length(venue.info(), owner, data, pool.key == key)?;
                Some((place, venue.info().name, watched))
            });
        if let Some((place, venue, watched)) = noted {
            let mut kept = index.outgrown.lock();
            if kept.len() < OUTGROWN || kept.contains_key(&key) {
                let outgrown = Outgrown {
                    venue,
                    place,
                    account: key,
                    pool: pool.key,
                    len: data.len(),
                    watched,
                };
                kept.insert(key, outgrown);
            }
        }
    }
}

impl Index {
    /// **The accounts pools read that changed length**, [`OUTGROWN`] at
    /// most, in the order of their addresses: those `store` still holds at
    /// a length their venue does not read. The others are forgotten here.
    pub fn outgrown(&self, store: &Store) -> Vec<Outgrown> {
        let mut kept = self.outgrown.lock();
        kept.retain(|key, o| match store.get(key) {
            Got::Present(held, ..) => self.registry.venues().get(o.place).is_some_and(|venue| {
                length(venue.info(), &held.owner, &held.data, o.pool == *key).is_some()
            }),
            Got::Absent(_) | Got::NotHeld => false,
        });
        kept.values().copied().collect()
    }
}
