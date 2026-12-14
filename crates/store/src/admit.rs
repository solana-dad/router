//! **Admission**: what comes into a row, and what a unit wants.
//!
//! - an account a venue claims ([`Writer::put`] with a role) is kept by
//!   its address, whether or not a pool was opened from it: a new key
//!   takes a free row, or a new place, and is charged what its shard grew
//!   by ([`crate::parts`]). It is never refused for want of room: the loop
//!   makes room for it first ([`Writer::put_room`]), and sweeps after it
//!   ([`Writer::sweep`]). A shard that has [`RowId::PLACES`] rows refuses,
//!   counted, which must not happen;
//! - a Token-2022 mint written by the feed can also make a row: the
//!   mint can be written before the first pool that wants it. Until that
//!   pool comes, the mint is an account alone, aged and swept normally;
//! - other accounts no venue claims are put only into a row held: one
//!   wanted, or one an earlier write made. Any other is dropped, counted
//!   under its owner: a trader's own state is not kept;
//! - a unit wants a row ([`Writer::want`]), which joins it to the unit.
//!   One unit's row is its own; a row more than one wants is shared, and
//!   becomes the own of the last left ([`crate::fresh`]).
//!
//! Every change of what a row holds or who wants it is told to the ages
//! as it is made ([`crate::histogram`]), so that what the store may
//! forget is known by age at every moment.

use std::sync::Arc;

use dad_source::{AccountWrite, WriteOrder};
use dad_token::{address::TOKEN_2022_PROGRAM, mint};
use dad_venue::{Address, Role};

use crate::api::{Class, Origin, Put, RowId, Tally, UnitId, Writer};
use crate::fresh::{Seen, UNITS};
use crate::histogram::bucket_of;
use crate::order::{self, Verdict};
use crate::owners::OVERFLOW;
use crate::parts::data_bytes;
use crate::ring::WAITED;
use crate::row::{Flags, Row, State};

/// What a row is filled with.
pub(crate) struct Fill {
    pub state: State,
    pub data: Option<Arc<[u8]>>,
    pub lamports: u64,
    pub owner: u16,
    pub slot: u64,
    pub order: WriteOrder,
    pub origin: Origin,
}

/// What an admission asks room for and could not have: what it adds, and
/// the row of its key where it had one.
pub(crate) type Asked = (u64, Option<RowId>);

/// A feed can deliver the only write of a Token-2022 mint before a pool
/// names it. Keep the write and its slot, not just a later node image.
/// Token accounts, uninitialized mints and node reads do not make a row.
pub(crate) fn feed_mint(write: &AccountWrite, origin: Origin) -> bool {
    origin == Origin::Feed
        && write.lamports != 0
        && write.owner == TOKEN_2022_PROGRAM
        && mint::extensions(&write.data).is_ok()
}

impl<'s> Writer<'s> {
    /// **Fills `row`**, the row `at`: the ledger told of its bytes'
    /// change, and the ages of what forgetting it frees; the bytes it held,
    /// for the caller to free with no lock held.
    pub(crate) fn fill(&mut self, at: RowId, row: &mut Row, fill: Fill) -> Option<Arc<[u8]>> {
        let seen = Seen::of(row);
        let was = row.data_len();
        let old = std::mem::replace(&mut row.data, fill.data);
        row.flags.set_state(fill.state);
        row.flags.set_origin(fill.origin);
        row.flags.set(Flags::PLACED, false);
        row.flags.set(Flags::PARTIAL, false);
        row.slot = fill.slot;
        row.order = fill.order.0;
        row.lamports = fill.lamports;
        row.owner = fill.owner;
        let now = row.data_len();
        if let Some(part) = self.store.data_part {
            self.store.ledger.credit(part, u32::from(was > 0), was);
            self.store.ledger.charge(part, u32::from(now > 0), now);
        }
        if let Some(unit) = self.changed(at, seen, Seen::of(row)) {
            self.stale.push(unit);
        }
        old
    }

    /// A slot as the store takes it, stamped and counted where it is too
    /// far past the head.
    pub(crate) fn stamp(&self, slot: u64) -> u64 {
        let (slot, stamped) = self.store.head.stamp(slot);
        if stamped {
            Tally::add(&self.store.tally.stamped);
        }
        slot
    }

    /// A shard had no place for a row: counted, and the ledger told.
    fn refused(&self) {
        Tally::add(&self.store.tally.refused);
        if let Some(part) = self.store.rows_part {
            self.store.ledger.refused(part);
        }
    }

    /// **The row of `key`, made where there is none** (awaiting bytes,
    /// charged) if `make`; its shard, its place and whether it is new.
    /// `None` where it is not made, or refused.
    fn row_of(&self, key: &Address, make: bool) -> Option<(u32, u32, bool)> {
        let (s, tag) = self.store.locate(key);
        let mut shard = self.store.shards[s as usize].write();
        if let Some(found) = shard.find(tag, key) {
            return Some((s, found.place, false));
        }
        if !make {
            return None;
        }
        let (before, free) = (shard.bytes(), shard.free_count());
        match shard.admit(tag, *key) {
            Some(place) => {
                let now = (shard.bytes(), shard.free_count());
                self.store.made_row(now.0 - before, (free, now.1));
                // Awaiting its bytes, it is as fresh as the head that
                // wanted it.
                if let Some(row) = shard.row_mut(place) {
                    row.slot = self.store.head.get().unwrap_or(0);
                }
                Some((s, place, true))
            }
            None => {
                drop(shard);
                self.refused();
                None
            }
        }
    }

    /// See [`Writer::put`].
    pub(crate) fn admit(&mut self, w: AccountWrite, role: Option<Role>, o: Origin) -> Put {
        match self.admit_within(&w, role, o, None) {
            Ok(put) => put,
            Err(_) => Put::Unwanted,
        }
    }

    /// **Puts `w`** where what it adds to what the store holds is no more
    /// than `room`, which is below 0 where the store is over its bound
    /// already (none: whatever it adds); else changes nothing, counts
    /// nothing, and says what it would add.
    pub(crate) fn admit_within(
        &mut self,
        w: &AccountWrite,
        role: Option<Role>,
        o: Origin,
        room: Option<i128>,
    ) -> Result<Put, Asked> {
        let store = self.store;
        let (slot, stamped) = store.head.stamp(w.slot);
        let stamp = || {
            if stamped {
                Tally::add(&store.tally.stamped);
            }
        };
        let order = if o == Origin::Feed {
            w.order
        } else {
            WriteOrder::UNKNOWN
        };
        let told = if o == Origin::Feed {
            self.places.of(w.cause, w.slot)
        } else {
            None
        };
        let bytes = if w.lamports == 0 {
            0
        } else {
            data_bytes(w.data.len())
        };
        let owner = self.numbers.number(&store.owners, &w.owner);
        let (s, tag) = store.locate(&w.key);
        let mut shard = store.shards[s as usize].write();
        let place = match shard.find(tag, &w.key) {
            Some(found) => found.place,
            None if role.is_none() && !feed_mint(w, o) => {
                drop(shard);
                stamp();
                self.numbers.dropped(&store.owners, &w.owner);
                return Ok(Put::Unwanted);
            }
            None => {
                if let Some(room) = room {
                    // A place let go is held already: a row given it
                    // takes only what the shard grows by, if anything.
                    let place_cost = shard.most_for_one();
                    let cost = bytes + place_cost + self.ages.most_for(bucket_of(slot));
                    if i128::from(cost) > room {
                        drop(shard);
                        return Err((cost, None));
                    }
                }
                let (before, free) = (shard.bytes(), shard.free_count());
                match shard.admit(tag, w.key) {
                    Some(place) => {
                        let now = (shard.bytes(), shard.free_count());
                        store.made_row(now.0 - before, (free, now.1));
                        place
                    }
                    None => {
                        drop(shard);
                        stamp();
                        self.refused();
                        return Ok(Put::Unwanted);
                    }
                }
            }
        };
        let at = RowId::new(s, place).unwrap_or(RowId::NONE);
        let Some(row) = shard.row_mut(place) else {
            return Ok(Put::Unwanted);
        };
        let pinned = row.flags.has(Flags::PINNED);
        // A watched input is read from the chain, never from a file.
        if o == Origin::Snapshot && pinned {
            stamp();
            Tally::add(&store.tally.older);
            return Ok(Put::Older(at));
        }
        let (put, tie) = if row.state() == State::Awaiting {
            (Put::New(at), false)
        } else {
            let left = store.left_over(row.slot, slot);
            match order::replaces(row, slot, order, o, told, left) {
                Verdict::Replaces => (Put::Replaced(at), false),
                Verdict::Ties => (Put::Replaced(at), true),
                Verdict::Older => {
                    stamp();
                    Tally::add(&store.tally.older);
                    return Ok(Put::Older(at));
                }
            }
        };
        if let Some(room) = room {
            // Its bytes, and what filing it and its unit again can take:
            // the lists of the write's bucket and of the unit's, and the
            // list of units to read again.
            let unit = Seen::of(row)
                .own
                .and_then(|u| self.fresh(u))
                .map(|(b, _)| b);
            let tables = self.ages.most_for(bucket_of(slot))
                + unit
                    .filter(|b| *b != bucket_of(slot))
                    .map_or(0, |b| self.ages.most_for(b))
                + if self.stale.len() == self.stale.capacity() {
                    (self.stale.capacity().max(4) * size_of::<u32>()) as u64
                } else {
                    0
                };
            let adds = (bytes + tables).saturating_sub(row.data_len());
            if i128::from(adds) > room {
                drop(shard);
                return Err((adds, Some(at)));
            }
        }
        stamp();
        if tie {
            Tally::add(&store.tally.ties);
        }
        let fill = if w.lamports == 0 {
            Fill {
                state: State::Absent,
                data: None,
                lamports: 0,
                owner: 0,
                slot,
                order,
                origin: o,
            }
        } else {
            // The bytes the row holds already, read again (a repair's
            // reread of every account after a snapshot, mostly): the row
            // keeps its own allocation, and the write's is let go. Taking
            // the write's would free the row's in another thread's page
            // and hold the copy in a new one; over a reread of the whole
            // store the allocator so holds both until each old page is
            // empty, as much again as the accounts' bytes.
            let data = match &row.data {
                Some(held) if **held == *w.data => held.clone(),
                _ => w.data.clone(),
            };
            Fill {
                state: State::Present,
                data: Some(data),
                lamports: w.lamports,
                owner,
                slot,
                order,
                origin: o,
            }
        };
        let old = self.fill(at, row, fill);
        // Placed as its transaction: a balance of the slot is judged
        // against it by place ([`crate::Writer::put_balance`]).
        if let Some(told) = told {
            row.flags.set(Flags::PLACED, true);
            row.order = u64::from(told);
        }
        let watched = pinned.then(|| row.data.clone());
        if row.owner == OVERFLOW && row.state() == State::Present {
            shard.overflow.insert(place, w.owner);
        } else {
            shard.overflow.remove(&place);
        }
        drop(shard);
        drop(old);
        if let Some(data) = watched {
            store.watched.written(&w.key, data.as_deref());
        }
        Ok(put)
    }

    /// See [`Writer::absent`].
    pub(crate) fn absence(&mut self, key: &Address, slot: u64) {
        let store = self.store;
        let (s, tag) = store.locate(key);
        let mut shard = store.shards[s as usize].write();
        let Some(found) = shard.find(tag, key) else {
            return;
        };
        let slot = self.stamp(slot);
        let at = RowId::new(s, found.place).unwrap_or(RowId::NONE);
        let Some(row) = shard.row_mut(found.place) else {
            return;
        };
        let left = store.left_over(row.slot, slot);
        let replaces = row.state() == State::Awaiting
            || order::replaces(row, slot, WriteOrder::UNKNOWN, Origin::Read, None, left)
                == Verdict::Replaces;
        if !replaces {
            return;
        }
        let fill = Fill {
            state: State::Absent,
            data: None,
            lamports: 0,
            owner: 0,
            slot,
            order: WriteOrder::UNKNOWN,
            origin: Origin::Read,
        };
        let old = self.fill(at, row, fill);
        let pinned = row.flags.has(Flags::PINNED);
        shard.overflow.remove(&found.place);
        drop(shard);
        drop(old);
        if pinned {
            store.watched.written(key, None);
        }
    }

    /// See [`Writer::want`]. A key its shard has no place for gets no row,
    /// and the refusal is counted: it is answered [`RowId::NONE`].
    pub(crate) fn wanted(&mut self, key: Address, unit: UnitId, class: Class) -> RowId {
        let Some((s, place, _)) = self.row_of(&key, true) else {
            return RowId::NONE;
        };
        let first = {
            let mut shard = self.store.shards[s as usize].write();
            match shard.row_mut(place) {
                Some(row) => {
                    let was = row.flags.has(Flags::WANTED);
                    row.flags.set(Flags::WANTED, true);
                    !was
                }
                None => false,
            }
        };
        let at = RowId::new(s, place).unwrap_or(RowId::NONE);
        self.joined(at, unit, class);
        if first {
            self.waited(&key);
        }
        at
    }

    /// See [`Writer::join`]. A unit numbered at or past [`UNITS`] is not
    /// one; the sysvars are no unit's.
    pub(crate) fn joined(&mut self, at: RowId, unit: UnitId, class: Class) {
        if at == RowId::NONE || unit == UnitId::NONE || unit.0 >= UNITS {
            return;
        }
        let store = self.store;
        let Some(locked) = store.shards.get(at.shard() as usize) else {
            return;
        };
        let u = unit.0;
        self.units.make(u);
        store.uses.reserve(u);
        let mut shard = locked.write();
        let Some(row) = shard.row_mut(at.place()) else {
            return;
        };
        if row.state() == State::Free || row.flags.has(Flags::PINNED) {
            return;
        }
        let was = Seen::of(row);
        let mut unlink = None;
        let mut members = [None, None];
        match row.tenants {
            0 => {
                row.unit = u;
                row.tenants = 1;
                row.flags.set_class(class);
                row.filed = self.units.make(u).first;
                self.units.make(u).first = at.raw();
            }
            1 if row.unit == u => row.flags.set_class(class),
            1 => {
                let first = row.unit;
                row.tenants = 2;
                row.unit = first ^ u;
                row.flags.set_class(Class::Shared);
                unlink = Some(first);
                members = [Some(first), Some(u)];
            }
            _ => {
                row.flags.set_class(Class::Shared);
                if !self.units.is_member(u, at) {
                    row.tenants += 1;
                    row.unit ^= u;
                    members[0] = Some(u);
                }
            }
        }
        let refresh = self.changed(at, was, Seen::of(row));
        drop(shard);
        if let Some(first) = unlink {
            self.unlink(first, at);
        }
        for unit in members.into_iter().flatten() {
            self.units.add_member(unit, at);
        }
        if let Some(unit) = refresh {
            self.refresh(unit);
        }
    }

    /// A balance for an account not wanted waits.
    pub(crate) fn wait(&mut self, b: &dad_source::BalanceWrite) {
        let store = self.store;
        if self.ring.push(b) {
            Tally::add(&store.tally.waited_out);
            if let Some(part) = store.balances_part {
                store.ledger.evicted(part, 1, WAITED);
            }
        }
        if let Some(part) = store.balances_part {
            store.ledger.charge(part, 1, WAITED);
        }
    }

    /// **The balances that waited for `key`**, now wanted, put.
    fn waited(&mut self, key: &Address) {
        let store = self.store;
        let (taken, all) = self.ring.take(key, store.head.get());
        if let Some(part) = store.balances_part {
            store.ledger.credit(part, all as u32, all as u64 * WAITED);
        }
        for b in &taken {
            self.balance(b);
        }
        self.ring.give_back(taken);
    }
}

#[cfg(test)]
mod tests {
    use dad_venue::Address;

    use crate::api::kit::{key, store, write, OWNER};
    use crate::{Got, Origin, Put, Role};

    /// **A trader's account is not kept**: an account no venue claims and
    /// nothing wanted makes no row and is counted under its owner, one of
    /// the table's or not. A venue's account is kept whether or not a pool
    /// was opened from it, and a write no venue claims then lands in its
    /// row (a pool closed, or that changed hands).
    #[test]
    fn a_traders_account_is_dropped_and_counted_under_its_owner() {
        let (store, ledger) = store();
        let mut w = store.writer().unwrap();
        let program = Address::new_from_array([0xAB; 32]);
        for n in 0..10 {
            assert_eq!(
                w.put(write(key(n), 5, &[1; 80]), None, Origin::Feed),
                Put::Unwanted
            );
        }
        for n in 10..13 {
            let put = w.put(
                dad_source::AccountWrite {
                    owner: program,
                    ..write(key(n), 5, &[1; 80])
                },
                None,
                Origin::Feed,
            );
            assert_eq!(put, Put::Unwanted);
        }
        assert!(store.keys().is_empty());
        assert_eq!(store.get(&key(3)), Got::NotHeld);
        let rows = ledger.report().part("store.rows").unwrap().entries;
        assert_eq!(rows, 2, "the two sysvars' rows alone");
        let dropped = store.counts().dropped;
        assert_eq!(dropped.len(), 2);
        assert_eq!(
            (dropped.get(&program), dropped.get(&OWNER)),
            (Some(&3), Some(&10))
        );
        let curve = key(40);
        assert!(matches!(
            w.put(write(curve, 6, &[2; 80]), Some(Role::Pool), Origin::Feed),
            Put::New(_)
        ));
        assert!(matches!(
            w.put(write(curve, 7, &[]), None, Origin::Feed),
            Put::Replaced(_)
        ));
        assert_eq!(store.keys(), [curve]);
        assert_eq!(store.dropped_beyond(), 0);
    }

    /// Only a whole, initialized Token-2022 mint written by the feed
    /// can make a row in advance, not a token account or a node read.
    #[test]
    fn an_unwanted_token_2022_mint_is_admitted_from_the_feed_only() {
        let (store, _) = store();
        let mut w = store.writer().unwrap();
        let mut data = [0; 166];
        data[45] = 1; // initialized
        data[165] = 1; // mint, not a token account
        let mint = dad_source::AccountWrite {
            owner: super::TOKEN_2022_PROGRAM,
            ..write(key(39), 8, &data)
        };
        assert_eq!(w.put(mint.clone(), None, Origin::Read), Put::Unwanted);
        assert_eq!(w.put(mint.clone(), None, Origin::Snapshot), Put::Unwanted);
        data[165] = 2; // token account
        let account = dad_source::AccountWrite {
            data: data.into(),
            ..mint
        };
        assert_eq!(w.put(account, None, Origin::Feed), Put::Unwanted);
        assert!(matches!(w.put(mint, None, Origin::Feed), Put::New(_)));
        assert!(matches!(store.get(&key(39)), Got::Present(_, 8, _)));
        assert_eq!(store.origin(&key(39)), Some(Origin::Feed));
    }

    /// **A write of the bytes a row holds keeps the row's allocation**:
    /// read again at a later slot, the same bytes replace (slot and origin
    /// move on), and the account a reader gets is the allocation it got
    /// before; other bytes are the write's own.
    ///
    /// Red: the write's allocation taken whatever it holds.
    #[test]
    fn the_same_bytes_read_again_keep_the_rows_allocation() {
        let (store, _ledger) = store();
        let mut w = store.writer().unwrap();
        let pool = key(41);
        let data = |got: Got| match got {
            Got::Present(account, slot, _) => (account.data, slot),
            other => panic!("{other:?}"),
        };
        w.put(
            write(pool, 6, &[3; 120]),
            Some(Role::Pool),
            Origin::Snapshot,
        );
        let (first, _) = data(store.get(&pool));
        let again = write(pool, 9, &[3; 120]);
        assert!(!std::sync::Arc::ptr_eq(&again.data, &first));
        assert!(matches!(w.put(again, None, Origin::Read), Put::Replaced(_)));
        let (kept, slot) = data(store.get(&pool));
        assert_eq!(slot, 9);
        assert!(
            std::sync::Arc::ptr_eq(&kept, &first),
            "the row's own allocation"
        );
        let other = write(pool, 10, &[4; 120]);
        let theirs = other.data.clone();
        w.put(other, None, Origin::Read);
        let (now, _) = data(store.get(&pool));
        assert!(
            std::sync::Arc::ptr_eq(&now, &theirs),
            "other bytes are the write's"
        );
    }
}
