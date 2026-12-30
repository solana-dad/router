//! **A request's derivation**: the pools of its coins that no account
//! names, found from the coins themselves.
//!
//! A launch curve's account does not name its coin, and a coin's pools
//! are by the million: the index keeps no table of curves and coins.
//! Every venue that keeps one market per coin at an address derived from
//! the coin says where ([`Venue::derive`]), and a request that names a
//! coin looks at each such pool ([`Index::look`]), on its own thread:
//!
//! - **opened**: the index publishes a state of it, in the coin's list:
//!   it is used as it is;
//! - **held, not opened**: its account is in the store, the index never
//!   opened it (nothing named its coin): it is opened here from what the
//!   store holds, with the coin it was derived from
//!   ([`Candidate::of_mint`]), and handed to the writer, which installs
//!   it at its next boundary ([`Look::work`]): the coin is quoted with no
//!   read;
//! - **proven absent**: the store holds its absence at a slot it follows
//!   the chain from with no hole ([`dad_store::Store::unverified`]):
//!   there is no such pool;
//! - **not held**: it is to be read, in one round with every other
//!   ([`Look::fetch`]), and the coin's mint with it where that is not held
//!   either.
//!
//! Each coin's pools are derived once and kept in the memo
//! ([`crate::memo`]); the writer works out from them whether every pool of
//! the coin was looked at ([`Looked`]), which is what a search reads
//! before it says there is no route. A coin found in a pool of one asked
//! for is looked at too, one step further and no more, where it is not a
//! hub nor busy: a route of three steps from a hub through a coin no
//! request named is found with no scan. A hub is never derived nor read
//! by coin: it is looked at in full.
//!
//! **A second tier: the pools a curve of the coin migrates into**
//! ([`Venue::successors`]), at addresses of the coin under another venue's
//! configs. They are derived and looked at as above only where the coin
//! has no pool that trades once every pool it derives was looked at: none
//! listed and none derived, or only curves that stopped. A coin whose
//! pool after its migration is listed pays nothing more; one whose pool
//! is not listed, one more round of reads. Once derived they are kept in
//! the memo beside the coin's pools and looked at with them at every look,
//! with no derivation. A pool found that way is not one its coin derives:
//! it names its mints, and is listed by them.
//!
//! [`Venue::derive`]: dad_venue::Venue::derive
//! [`Venue::successors`]: dad_venue::Venue::successors
//! [`Candidate::of_mint`]: dad_venue::Candidate::of_mint

use std::sync::Arc;

use dad_search::market::{Looked, Market, Status, VenueIx};
use dad_search::route::VenueSet;
use dad_store::Got;
use dad_venue::{Address, Candidate, Refusal, Role};

use crate::api::Index;
use crate::memo::Cand;
use crate::open::Opened;
use crate::state::PoolState;

/// **What a request's derivation found** ([`Index::look`]): for each coin
/// looked at, whether every pool it derives was; the accounts to read in
/// one round; and what to hand the writer ([`Look::work`]). Kept by a
/// request and cleared by each look.
#[derive(Default)]
pub struct Look {
    pub(crate) coins: Vec<(Address, Looked)>,
    pub(crate) fetch: Vec<Address>,
    pub(crate) opened: Vec<Opened>,
    pub(crate) derived: Vec<(Address, Box<[Cand]>)>,
    /// The pools a curve of each coin migrates into, where this look
    /// derived them (the second tier).
    pub(crate) successors: Vec<(Address, Box<[Cand]>)>,
    /// A coin it found looked at in full where the writer's last word was
    /// not (an absence verified since, a hole repaired): the coins are to
    /// be worked out again.
    pub(crate) stale: bool,
    pub(crate) derivations: u32,
    successions: u32,
    /// The coins one step further, to look at once the asked ones are.
    second: Vec<Address>,
}

impl Look {
    pub fn new() -> Look {
        Look::default()
    }

    fn clear(&mut self) {
        self.coins.clear();
        self.fetch.clear();
        self.opened.clear();
        self.derived.clear();
        self.successors.clear();
        self.stale = false;
        self.derivations = 0;
        self.successions = 0;
        self.second.clear();
    }

    /// **Whether every pool `coin` derives was looked at**: opened,
    /// refused or proven absent ([`Looked::Complete`]); some to be read
    /// ([`Looked::Fetching`]); [`Looked::Unknown`] for a coin not looked
    /// at, and for one a pool of which the store forgot and the index has
    /// not published again.
    pub fn looked(&self, coin: &Address) -> Looked {
        self.coins
            .iter()
            .find(|(c, _)| c == coin)
            .map_or(Looked::Unknown, |(_, looked)| *looked)
    }

    /// **The accounts to read**, each once, in the order they were found:
    /// the pools not held, an account a pool opened here lacks, a coin's
    /// mint not held where a pool of it is still to be read.
    pub fn fetch(&self) -> &[Address] {
        &self.fetch
    }

    /// The coins looked at, the asked ones first, then those one step
    /// further.
    pub fn coins(&self) -> impl Iterator<Item = (Address, Looked)> + '_ {
        self.coins.iter().copied()
    }

    /// How many pools this look opened from the store.
    pub fn opened(&self) -> usize {
        self.opened.len()
    }

    /// How many derivations it made: one a venue for each coin the memo
    /// did not hold.
    pub fn derivations(&self) -> u32 {
        self.derivations
    }

    /// How many derivations of the second tier it made: one a venue for
    /// each coin whose successors it derived.
    pub fn successions(&self) -> u32 {
        self.successions
    }

    fn ask(&mut self, key: Address) {
        if !self.fetch.contains(&key) {
            self.fetch.push(key);
        }
    }
}

impl Index {
    /// **The successor addresses already derived for `coin`**, and
    /// whether it is still waiting for a new market. This does not derive
    /// anything or ask for a read. An underived curve's stop does not set
    /// the migration flag used by search, but still needs a watch when
    /// the stopped curve is listed and no other pool trades.
    pub fn successor_watches(&self, coin: &Address) -> (bool, Vec<Address>) {
        let mint = self.keys.get(coin);
        let migrating = mint.is_some_and(|id| self.migrates(id));
        let Some(entry) = self.derived.get(coin) else {
            return (migrating, Vec::new());
        };
        let successors = entry.successors.as_deref().unwrap_or_default();
        let waiting = migrating
            || (!successors.is_empty()
                && mint.is_some_and(|id| {
                    let listed = self.listed_states(id);
                    !listed.iter().any(|s| alive(&s.status))
                        && listed.iter().any(|s| {
                            matches!(s.status, Status::Stopped(_))
                                && !entry
                                    .cands
                                    .iter()
                                    .chain(successors)
                                    .any(|c| c.pool == s.key)
                        })
                }));
        (waiting, successors.iter().map(|cand| cand.pool).collect())
    }

    /// **Looks at the pools `coins` derive**, and one step further, into
    /// `look`. Every venue that keeps one market per coin at an address
    /// derived from the coin says where (`Venue::derive`, kept per coin in
    /// the index's memo); each such pool is used where the index publishes
    /// it, opened here from the store with its coin where the store holds
    /// it and nothing named its coin, nothing more where the store holds
    /// its absence at a slot it follows the chain from with no hole, and
    /// asked to be read where it is not held ([`Look::fetch`]), the coin's
    /// mint with it where that is not held either. A coin of a pool found
    /// is looked at one step further, where it is not a hub nor busy; a
    /// hub is never derived nor read by coin.
    ///
    /// Reads the store, never the node, and waits for nothing: a pool
    /// opened here is handed to the writer by [`Look::work`], which
    /// installs it at its next boundary.
    pub fn look(&self, coins: &[Address], look: &mut Look) {
        look.clear();
        for coin in coins {
            if !look.coins.iter().any(|(c, _)| c == coin) {
                self.look_at(coin, true, look);
            }
        }
        let mut second = std::mem::take(&mut look.second);
        for coin in &second {
            if !look.coins.iter().any(|(c, _)| c == coin) {
                self.look_at(coin, false, look);
            }
        }
        second.clear();
        look.second = second;
    }

    /// **The pools of `coin` a hole in the feed may have made**, into
    /// `out`: those it derives on `venues`, and those a curve of it
    /// migrates into, read not on chain at a slot the store does not verify
    /// now ([`dad_store::Store::unverified`]), or let go by it. They are in
    /// no list, so no search meets them, and the coin says it was looked
    /// for in full, as it was before the hole. None while the gate is down
    /// ([`Index::gate_up`]), nor of a coin no request looked at, which says
    /// so itself.
    pub fn unproven(&self, coin: &Address, venues: VenueSet, out: &mut Vec<Address>) {
        if !self.gate_up() {
            return;
        }
        let Some(memo) = self.derived.get(coin) else {
            return;
        };
        let store = &*self.reads.store;
        let successors = memo.successors.as_deref().unwrap_or_default();
        for cand in memo.cands.iter().chain(successors) {
            let unproven = match store.get(&cand.pool) {
                Got::Absent(slot) => store.unverified(slot),
                Got::NotHeld => true,
                Got::Present(..) => false,
            };
            if unproven && venues.has(VenueIx(cand.place)) && !out.contains(&cand.pool) {
                out.push(cand.pool);
            }
        }
    }

    /// Looks at the pools `coin` derives; where `first`, notes the coins
    /// one step further.
    fn look_at(&self, coin: &Address, first: bool, look: &mut Look) {
        let id = self.keys.get(coin);
        if id.is_some_and(|id| self.hubs.contains(&id)) {
            look.coins.push((*coin, Looked::Complete));
            return;
        }
        let memo = self.derived.get(coin);
        let derived;
        let cands: &[Cand] = match &memo {
            Some(memo) => {
                memo.use_at(self.head());
                &memo.cands
            }
            None => {
                derived = self.derive(coin, look);
                &derived
            }
        };
        // The coin's pools as published: the opened ones are among them,
        // found by the number the memo keeps, else in the coin's list.
        let listed = id.map_or_else(Vec::new, |id| self.listed_states(id));
        let store = &*self.reads.store;
        let mut complete = true;
        // Whether a pool of the coin trades, or will once read: one listed
        // or derived that is not stopped. A busy coin's pools are many.
        let mut trades = id.is_some_and(|id| self.is_busy(id))
            || listed.iter().any(|state| alive(&state.status));
        for (at, cand) in cands.iter().enumerate() {
            let published = memo
                .as_ref()
                .and_then(|m| m.id(at))
                .and_then(|id| self.state(id.0))
                .filter(|s| s.key == cand.pool)
                .or_else(|| listed.iter().find(|s| s.key == cand.pool).cloned());
            if let Some(state) = published {
                // Refused for its bytes, it is in no list: looked at too.
                if let Status::Missing(k) = &state.status {
                    look.ask(*k);
                }
                trades |= alive(&state.status);
                continue;
            }
            match store.get(&cand.pool) {
                Got::Present(_, slot, _) if store.unverified(slot) => {
                    look.ask(cand.pool);
                    complete = false;
                }
                Got::Present(account, _, _) => {
                    let Some(venue) = self.registry.venues().get(usize::from(cand.place)) else {
                        continue;
                    };
                    let at = match cand.known {
                        true => Candidate::account(cand.pool),
                        false => Candidate::of_mint(cand.pool, *coin),
                    };
                    match venue.open(&at, store) {
                        Ok(pool) => {
                            trades |= venue.trading(Role::Pool, &account.data) != Some(false);
                            if first {
                                let pair = pool.pair();
                                for mint in [pair.base.mint, pair.quote.mint] {
                                    if mint != *coin {
                                        look.second.push(mint);
                                    }
                                }
                            }
                            look.opened.push(Opened {
                                pool,
                                coin: *coin,
                                place: cand.place,
                                successor: cand.known,
                            });
                        }
                        Err(Refusal::NotHeld(k)) => {
                            look.ask(k);
                            complete = false;
                        }
                        // Refused for what is held: looked at.
                        Err(_) => {}
                    }
                }
                Got::Absent(slot) if !store.unverified(slot) => {}
                Got::Absent(_) | Got::NotHeld => {
                    look.ask(cand.pool);
                    complete = false;
                }
            }
        }
        // The second tier: once every pool the coin derives was looked at
        // and none trades, or where the memo holds it already.
        let held = memo.as_ref().and_then(|m| m.successors.as_deref());
        if held.is_some() || (complete && !trades) {
            let succeeded;
            let successors: &[Cand] = match held {
                Some(held) => held,
                None => {
                    succeeded = self.succeed(coin, look);
                    &succeeded
                }
            };
            for cand in successors {
                complete &= self.look_at_successor(coin, cand, &listed, look);
            }
        }
        if !complete && matches!(store.get(coin), Got::NotHeld) {
            look.ask(*coin);
        }
        if complete
            && memo
                .as_ref()
                .is_some_and(|m| m.looked() != Looked::Complete)
        {
            look.stale = true;
        }
        if first {
            if let Some(id) = id {
                for state in &listed {
                    for mint in state.mints {
                        if mint != id {
                            look.second.push(self.mint_key(mint));
                        }
                    }
                }
            }
            // A hub one step further is not looked at; nor a busy mint.
            let hubs = &self.hubs;
            let keys = &self.keys;
            look.second.retain(|m| {
                keys.get(m)
                    .is_none_or(|id| !hubs.contains(&id) && !self.is_busy(id))
            });
        }
        look.coins.push((
            *coin,
            match (complete, id.is_some_and(|id| self.forgets(id))) {
                (false, _) => Looked::Fetching,
                // A pool of it forgotten by the store: not looked at in full.
                (true, true) => Looked::Unknown,
                (true, false) => Looked::Complete,
            },
        ));
    }

    /// Every venue's pools of `coin`, each venue asked once and counted,
    /// handed to the writer for the memo.
    fn derive(&self, coin: &Address, look: &mut Look) -> Box<[Cand]> {
        let mut cands = Vec::new();
        for (place, venue) in self.registry.venues().iter().enumerate() {
            look.derivations += 1;
            for c in venue.derive(coin) {
                cands.push(Cand {
                    pool: c.pool,
                    place: place as u16,
                    known: false,
                });
            }
            for pool in venue.known(coin) {
                cands.push(Cand {
                    pool,
                    place: place as u16,
                    known: true,
                });
            }
        }
        let cands: Box<[Cand]> = cands.into();
        look.derived.push((*coin, cands.clone()));
        cands
    }

    /// The pools a curve of `coin` migrates into, each venue asked once
    /// and counted, handed to the writer for the memo.
    fn succeed(&self, coin: &Address, look: &mut Look) -> Box<[Cand]> {
        let mut cands = Vec::new();
        for (place, venue) in self.registry.venues().iter().enumerate() {
            look.successions += 1;
            for c in venue.successors(coin) {
                cands.push(Cand {
                    pool: c.pool,
                    place: place as u16,
                    known: false,
                });
            }
        }
        let cands: Box<[Cand]> = cands.into();
        look.successors.push((*coin, cands.clone()));
        cands
    }

    /// **Looks at a pool a curve of `coin` migrates into**, as at a pool
    /// the coin derives, but that it is not one: listed by its own mints
    /// where it is published, opened from the store by its account where
    /// the index holds it and never opened it, and asked to be read where
    /// it is not held. `true` where it was looked at in full.
    fn look_at_successor(
        &self,
        coin: &Address,
        cand: &Cand,
        listed: &[Arc<PoolState>],
        look: &mut Look,
    ) -> bool {
        if let Some(state) = listed.iter().find(|s| s.key == cand.pool) {
            if let Status::Missing(k) = &state.status {
                look.ask(*k);
            }
            return true;
        }
        let store = &*self.reads.store;
        match store.get(&cand.pool) {
            Got::Present(_, slot, _) if store.unverified(slot) => {
                look.ask(cand.pool);
                false
            }
            Got::Present(..) => {
                let Some(venue) = self.registry.venues().get(usize::from(cand.place)) else {
                    return true;
                };
                match venue.open(&Candidate::account(cand.pool), store) {
                    Ok(pool) => {
                        look.opened.push(Opened {
                            pool,
                            coin: *coin,
                            place: cand.place,
                            successor: true,
                        });
                        true
                    }
                    Err(Refusal::NotHeld(k)) => {
                        look.ask(k);
                        false
                    }
                    // Refused for what is held: looked at.
                    Err(_) => true,
                }
            }
            Got::Absent(slot) if !store.unverified(slot) => true,
            Got::Absent(_) | Got::NotHeld => {
                look.ask(cand.pool);
                false
            }
        }
    }

    /// The states of the pools in the list of `mint`: none for a busy
    /// mint, which keeps no list.
    fn listed_states(&self, mint: dad_search::market::MintId) -> Vec<Arc<PoolState>> {
        self.mints
            .get(mint.0)
            .and_then(|row| {
                row.list.with(|list| {
                    let list = list.filter(|l| !l.busy)?;
                    Some(
                        list.edges
                            .iter()
                            .filter_map(|e| self.state(crate::cell::place(e.pool)))
                            .collect(),
                    )
                })
            })
            .unwrap_or_default()
    }
}

/// **Whether a pool in `status` trades, or will once read**: not stopped,
/// not refused.
pub(crate) fn alive(status: &Status) -> bool {
    !matches!(status, Status::Stopped(_) | Status::Refused(_))
}
