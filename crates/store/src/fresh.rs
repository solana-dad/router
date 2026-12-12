//! **Freshness**: what each thing the store may forget is as fresh as,
//! and which rows go together.
//!
//! - A **unit** is a pool and the accounts only it reads. It is as fresh
//!   as the latest slot the chain wrote one of its own accounts (not a far
//!   array, not one another unit reads too), or the latest 64-slot bucket
//!   a quote was served through it ([`Store::used`]), whichever is later:
//!   a quiet pool quoted lately outlives a noisy account nobody reads.
//! - An **account alone** (no unit wants it) and a **far array** of a
//!   unit are each as fresh as their own last write.
//! - A **shared** account (more than one unit wants it) is not forgotten
//!   alone: it leaves with its last unit.
//! - What the follower holds of a unit beside its rows, its **state**
//!   ([`Writer::state`]), is as fresh as the unit, and filed with it in a
//!   class of its own.
//!
//! The writer keeps a table of units by number (the index's numbers,
//! dense from 0). A unit's own rows are a list threaded through the rows
//! themselves (a held row's `filed` names the next); a shared row keeps
//! how many units want it (`tenants`) and the XOR of their numbers in its
//! `unit`, so that when one is left it is that number; each unit keeps a
//! list of the shared rows it wants. A unit that leaves lets go of what it
//! shares in as many steps as it shares rows.
//!
//! A serve thread stamps a unit's use with one relaxed load and, once
//! every 64 slots at most, one relaxed store ([`Store::used`]); the
//! writer reads the stamp when the sweep reaches the unit, and files it
//! again if it was used since.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use dad_cells::Slab;
use dad_venue::Address;

use crate::api::{Class, RowId, Store, UnitId, Writer};
use crate::histogram::{bucket_of, OWN, STATE, UNIT_ENTRY};
use crate::parts::PLACE;
use crate::row::{Flags, Row, State};

/// **The most units the store keeps a table of**: a unit numbered at or
/// past it is not one, and its accounts stand alone. The index numbers
/// its pools from 0, one a place it keeps and gives back.
pub const UNITS: u32 = 1 << 24;

/// No row, no member.
pub(crate) const NO: u32 = u32::MAX;
/// A unit not filed: it has no own account to be as fresh as.
pub(crate) const NOT_FILED: u64 = u64::MAX;

/// **The most units stamped and not yet filed again** the writer is told
/// of; past them a stamp is found when the sweep reaches its unit.
pub const STAMPED: usize = 256;

/// **The units' use stamps**, which any thread writes: the 64-slot
/// bucket of the last quote served through each, plus one; 0: none. Beside
/// them, the units stamped since the writer last looked, which it files
/// again as fresh as their stamp.
pub(crate) struct Uses {
    stamps: Slab<AtomicU32>,
    stamped: Mutex<Vec<u32>>,
}

impl Default for Uses {
    fn default() -> Uses {
        Uses {
            stamps: Slab::new(),
            stamped: Mutex::new(Vec::with_capacity(STAMPED)),
        }
    }
}

impl Uses {
    /// A stamp for each unit up to `unit`.
    pub fn reserve(&self, unit: u32) {
        self.stamps.reserve(unit.saturating_add(1));
    }

    /// What the stamps and the list of units stamped hold from the
    /// allocator.
    pub fn bytes(&self) -> u64 {
        let list = self.stamped.lock().map_or(0, |list| list.capacity());
        (u64::from(self.stamps.capacity()) * std::mem::size_of::<AtomicU32>() as u64)
            + (list * std::mem::size_of::<u32>()) as u64
    }

    /// **The units stamped since the last time**, swapped into `into`,
    /// which is emptied first: no allocation on either side.
    pub fn take(&self, into: &mut Vec<u32>) {
        into.clear();
        if let Ok(mut list) = self.stamped.lock() {
            std::mem::swap(&mut *list, into);
        }
    }

    /// The bucket of `unit`'s last use.
    pub fn get(&self, unit: u32) -> Option<u64> {
        match self.stamps.get(unit)?.load(Ordering::Relaxed) {
            0 => None,
            b => Some(u64::from(b - 1)),
        }
    }

    /// `unit` left: its stamp with it.
    pub fn clear(&self, unit: u32) {
        if let Some(stamp) = self.stamps.get(unit) {
            stamp.store(0, Ordering::Relaxed);
        }
    }
}

impl Store {
    /// **A quote was served through `unit`**, at the head: the unit is as
    /// fresh as the head's 64-slot bucket. One relaxed load, and a relaxed
    /// store only where the stamp is of an earlier bucket: at most one
    /// store a unit every 64 slots, however many quotes, and then the unit
    /// is put on a list of [`STAMPED`] the writer reads at its next call,
    /// where its lock is free at once: a serve thread never waits. Whether
    /// it stored.
    /// Nothing for a unit numbered past those the store has a stamp for,
    /// nor before the slot lane's first slot.
    pub fn used(&self, unit: UnitId) -> bool {
        let Some(head) = self.head.get() else {
            return false;
        };
        let Some(stamp) = self.uses.stamps.get(unit.0) else {
            return false;
        };
        let now = (bucket_of(head).min(u64::from(u32::MAX - 1)) + 1) as u32;
        if stamp.load(Ordering::Relaxed) >= now {
            return false;
        }
        stamp.store(now, Ordering::Relaxed);
        // Never a wait: a list another thread holds this moment is passed,
        // and the sweep finds the stamp when it reaches the unit.
        if let Ok(mut list) = self.uses.stamped.try_lock() {
            if list.len() < list.capacity() {
                list.push(unit.0);
            }
        }
        true
    }
}

/// **A unit as the writer keeps it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Unit {
    /// Its first own row (the next is in that row's `filed`), or [`NO`].
    pub first: u32,
    /// The first of the shared rows it wants, in the members' list.
    pub member: u32,
    /// The latest slot of its own rows that are not far arrays; 0: none.
    pub written: u64,
    /// What forgetting its own rows that are not far arrays frees.
    pub bytes: u64,
    /// The bucket it is filed at among the ages, or [`NOT_FILED`].
    pub filed: u64,
    /// Its own rows that are not far arrays.
    pub own: u32,
    /// What its follower holds of it beside its rows, filed in the class
    /// of states at `filed`; 0: none.
    pub state: u64,
}

impl Unit {
    /// A unit with nothing: what one forgotten is left as.
    pub const EMPTY: Unit = Unit {
        first: NO,
        member: NO,
        written: 0,
        bytes: 0,
        filed: NOT_FILED,
        own: 0,
        state: 0,
    };
}

/// One shared row a unit wants, in that unit's list.
#[derive(Debug, Clone, Copy)]
struct Member {
    row: u32,
    next: u32,
}

/// **The writer's table of units**, and the lists of the shared rows each
/// wants.
#[derive(Debug, Default)]
pub(crate) struct Units {
    table: Vec<Unit>,
    members: Vec<Member>,
    /// The first member let go, the next in its `next`; [`NO`]: none.
    spare: u32,
}

impl Units {
    /// What the table and the lists hold from the allocator.
    pub fn bytes(&self) -> u64 {
        (self.table.capacity() * std::mem::size_of::<Unit>()
            + self.members.capacity() * std::mem::size_of::<Member>()) as u64
    }

    pub fn get(&self, unit: u32) -> Option<&Unit> {
        self.table.get(unit as usize)
    }

    /// `unit`'s place, made where the table is shorter.
    pub fn make(&mut self, unit: u32) -> &mut Unit {
        if self.table.is_empty() {
            self.spare = NO;
        }
        let at = unit as usize;
        if at >= self.table.len() {
            self.table.resize(at + 1, Unit::EMPTY);
        }
        &mut self.table[at]
    }

    fn unit_mut(&mut self, unit: u32) -> Option<&mut Unit> {
        self.table.get_mut(unit as usize)
    }

    /// Whether `unit` lists the shared row `row`.
    pub fn is_member(&self, unit: u32, row: RowId) -> bool {
        let mut at = self.get(unit).map_or(NO, |u| u.member);
        while let Some(m) = self.members.get(at as usize) {
            if m.row == row.raw() {
                return true;
            }
            at = m.next;
        }
        false
    }

    /// `unit` lists the shared row `row`.
    pub fn add_member(&mut self, unit: u32, row: RowId) {
        let next = self.make(unit).member;
        let node = Member {
            row: row.raw(),
            next,
        };
        let at = match self.members.get_mut(self.spare as usize) {
            Some(spare) => {
                let at = self.spare;
                self.spare = spare.next;
                *spare = node;
                at
            }
            None => {
                self.members.push(node);
                (self.members.len() - 1) as u32
            }
        };
        self.make(unit).member = at;
    }

    /// `unit` lists `row` no more.
    pub fn drop_member(&mut self, unit: u32, row: RowId) {
        let mut prev = NO;
        let mut at = self.get(unit).map_or(NO, |u| u.member);
        while let Some(&m) = self.members.get(at as usize) {
            if m.row == row.raw() {
                match self.members.get_mut(prev as usize) {
                    Some(p) => p.next = m.next,
                    None => {
                        if let Some(u) = self.unit_mut(unit) {
                            u.member = m.next;
                        }
                    }
                }
                self.members[at as usize].next = self.spare;
                self.spare = at;
                return;
            }
            prev = at;
            at = m.next;
        }
    }

    /// **The shared rows `unit` wants**, its list let go.
    pub fn take_members(&mut self, unit: u32) -> Vec<RowId> {
        let mut rows = Vec::new();
        let mut at = self.get(unit).map_or(NO, |u| u.member);
        while let Some(&m) = self.members.get(at as usize) {
            rows.push(RowId::from_raw(m.row));
            self.members[at as usize].next = self.spare;
            self.spare = at;
            at = m.next;
        }
        if let Some(u) = self.unit_mut(unit) {
            u.member = NO;
        }
        rows
    }
}

/// **What a row is to forgetting**, read under its lock: where it is
/// filed alone (an account alone, or a far array), the unit whose own
/// account it is where it is one (not far), what forgetting it frees, and
/// its slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seen {
    /// Its class among the ages and its bucket, where it is filed alone.
    pub alone: Option<(usize, u64)>,
    /// The unit it is an own account of, not far.
    pub own: Option<u32>,
    pub fig: u64,
    pub slot: u64,
}

impl Seen {
    pub fn of(row: &Row) -> Seen {
        let fig = PLACE + row.data_len();
        let mut seen = Seen {
            alone: None,
            own: None,
            fig,
            slot: row.slot,
        };
        if row.flags.has(Flags::PINNED) {
            return seen;
        }
        match (row.state(), row.tenants) {
            (State::Free, _) | (State::Awaiting, 0) => {}
            (_, 0) => seen.alone = Some((OWN, bucket_of(row.slot))),
            (_, 1) if row.flags.class() == Class::Far => {
                seen.alone = Some((crate::histogram::FAR, bucket_of(row.slot)))
            }
            (_, 1) => seen.own = Some(row.unit),
            _ => {}
        }
        seen
    }
}

impl Writer<'_> {
    /// **The bucket `unit` is as fresh as**: of its latest own write and
    /// its last use; and that as a slot. `None` with no own account.
    pub(crate) fn fresh(&self, unit: u32) -> Option<(u64, u64)> {
        let u = self.units.get(unit)?;
        if u.own == 0 {
            return None;
        }
        let written = bucket_of(u.written);
        Some(match self.store.uses.get(unit) {
            Some(used) if used > written => (used, used.saturating_mul(64)),
            _ => (written, u.written),
        })
    }

    /// **The units stamped since the last call, filed again** as fresh as
    /// their stamps.
    pub(crate) fn drain_uses(&mut self) {
        let mut stamped = std::mem::take(&mut self.stamped);
        self.store.uses.take(&mut stamped);
        for &unit in &stamped {
            if self.units.get(unit).is_some_and(|u| u.own > 0) {
                self.unit_set(unit, |_| {});
            }
        }
        stamped.clear();
        self.stamped = stamped;
    }

    /// **Changes `unit`** by `change`, and files it again where it is now
    /// as fresh as another bucket, or no more filed.
    pub(crate) fn unit_set(&mut self, unit: u32, change: impl FnOnce(&mut Unit)) {
        let was = *self.units.make(unit);
        change(self.units.make(unit));
        let filed = self.fresh(unit).map_or(NOT_FILED, |(b, _)| b);
        let now = self.units.make(unit);
        now.filed = filed;
        let now = *now;
        let entry = UNIT_ENTRY | u64::from(unit);
        if was.filed == now.filed {
            if now.filed != NOT_FILED {
                self.ages.add(OWN, now.filed, was.bytes, now.bytes);
                match (was.state, now.state) {
                    (0, 0) => {}
                    (0, bytes) => self.ages.file(STATE, now.filed, entry, bytes),
                    (bytes, 0) => self.ages.unfile(STATE, now.filed, bytes),
                    (a, b) => self.ages.add(STATE, now.filed, a, b),
                }
            }
            return;
        }
        if was.filed != NOT_FILED {
            self.ages.unfile(OWN, was.filed, was.bytes);
            if was.state > 0 {
                self.ages.unfile(STATE, was.filed, was.state);
            }
        }
        if now.filed != NOT_FILED {
            self.ages.file(OWN, now.filed, entry, now.bytes);
            if now.state > 0 {
                self.ages.file(STATE, now.filed, entry, now.state);
            }
        }
    }

    /// **The follower holds `bytes` of `unit` beside its rows** (see
    /// [`Writer::state`]).
    pub(crate) fn state_of(&mut self, unit: UnitId, bytes: u64) {
        if unit == UnitId::NONE || unit.0 >= UNITS {
            return;
        }
        if self.units.get(unit.0).is_none_or(|u| u.state == bytes) && bytes == 0 {
            return;
        }
        self.unit_set(unit.0, |u| u.state = bytes);
    }

    /// **`at` changed from `was` to `now`**, under its lock: the ages and
    /// the units told. The unit whose freshness is to be read again from
    /// its rows, once no lock is held: one an own account left.
    pub(crate) fn changed(&mut self, at: RowId, was: Seen, now: Seen) -> Option<u32> {
        match (was.alone, now.alone) {
            (Some(a), Some(b)) if a == b => self.ages.add(a.0, a.1, was.fig, now.fig),
            (a, b) => {
                if let Some((class, bucket)) = a {
                    self.ages.unfile(class, bucket, was.fig);
                }
                if let Some((class, bucket)) = b {
                    self.ages.file(class, bucket, u64::from(at.raw()), now.fig);
                }
            }
        }
        match (was.own, now.own) {
            (Some(u), Some(v)) if u == v => {
                self.unit_set(u, |x| {
                    x.bytes = x.bytes.saturating_sub(was.fig) + now.fig;
                    x.written = x.written.max(now.slot);
                });
                // A row awaiting its bytes was as fresh as the head that
                // wanted it; its bytes may be of an earlier slot.
                (now.slot < was.slot).then_some(u)
            }
            (a, b) => {
                if let Some(v) = b {
                    self.unit_set(v, |x| {
                        x.written = if x.own == 0 {
                            now.slot
                        } else {
                            x.written.max(now.slot)
                        };
                        x.own += 1;
                        x.bytes += now.fig;
                    });
                }
                let u = a?;
                self.unit_set(u, |x| {
                    x.own = x.own.saturating_sub(1);
                    x.bytes = x.bytes.saturating_sub(was.fig);
                    if x.own == 0 {
                        x.written = 0;
                    }
                });
                Some(u)
            }
        }
    }

    /// What a walk of rows reads of one: the next in its list, its key, its
    /// slot, whether it is a far array, and what forgetting it frees.
    pub(crate) fn walk(&self, at: RowId) -> Option<(u32, Address, u64, bool, u64)> {
        let locked = self.store.shards.get(at.shard() as usize)?;
        let shard = locked.read();
        let row = shard.row(at.place())?;
        if row.state() == State::Free {
            return None;
        }
        Some((
            row.filed,
            row.key,
            row.slot,
            row.flags.class() == Class::Far,
            PLACE + row.data_len(),
        ))
    }

    /// **`unit`'s own rows**, each with its key and whether it is far.
    pub(crate) fn own_rows(&self, unit: u32) -> Vec<(RowId, Address, u64, bool)> {
        let mut rows = Vec::new();
        let mut at = self.units.get(unit).map_or(NO, |u| u.first);
        while at != NO {
            let row = RowId::from_raw(at);
            let Some((next, key, slot, far)) = self.walk(row).map(|w| (w.0, w.1, w.2, w.3)) else {
                break;
            };
            rows.push((row, key, slot, far));
            at = next;
        }
        rows
    }

    /// **`unit`'s latest own write, read again from its rows**: one that
    /// was the latest may have left it.
    pub(crate) fn refresh(&mut self, unit: u32) {
        let latest = self
            .own_rows(unit)
            .iter()
            .filter(|(.., far)| !far)
            .map(|(_, _, slot, _)| *slot)
            .max();
        self.unit_set(unit, |x| {
            x.written = if x.own == 0 { 0 } else { latest.unwrap_or(0) }
        });
    }

    /// **`at` leaves `unit`'s list of own rows.**
    pub(crate) fn unlink(&mut self, unit: u32, at: RowId) {
        let first = self.units.get(unit).map_or(NO, |u| u.first);
        if first == at.raw() {
            let next = self.walk(at).map_or(NO, |w| w.0);
            self.units.make(unit).first = next;
            return;
        }
        let mut prev = first;
        while prev != NO {
            let Some((next, ..)) = self.walk(RowId::from_raw(prev)) else {
                return;
            };
            if next == at.raw() {
                let after = self.walk(at).map_or(NO, |w| w.0);
                let p = RowId::from_raw(prev);
                if let Some(locked) = self.store.shards.get(p.shard() as usize) {
                    if let Some(row) = locked.write().row_mut(p.place()) {
                        row.filed = after;
                    }
                }
                return;
            }
            prev = next;
        }
    }
}
