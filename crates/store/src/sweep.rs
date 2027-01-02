//! **Forgetting to make room**, after each event and before each
//! admission.
//!
//! The store weighs what the state tier holds, each free place counted
//! as room ([`Store::held`]), against the tier's bound:
//!
//! - **over 100 %** a cutoff is read from the ages ([`crate::histogram`]):
//!   an age `A` such that what is at least `A` old (units, accounts alone),
//!   at least `A/2` old (states) or at least `A/8` old (far arrays) is the
//!   excess down to 90 %; for an admission, over what it may forget: not
//!   the account it writes, nor that account's unit and its state. Then
//!   the oldest goes first, step by step, at most a given number of rows a
//!   step ([`Writer::sweep`]; the loop gives 4,096 between two events),
//!   until the store is under 90 %. A unit goes whole: the follower is told
//!   first, then the unit leaves every row it shares (one it was the last
//!   but one of becomes the last's own), then its own rows go, far arrays
//!   among them. What the follower holds of a unit beside its rows (its
//!   state, [`Writer::state`]) ages twice as fast and goes alone: the
//!   follower is told, and no row goes. Of things equally old, a far array
//!   goes first, then a state, then a unit or an account alone. **Nothing fresher than the cutoff goes**: a unit reached
//!   that was used since it was filed is filed again where it is now as
//!   fresh. Where nothing that old is left and the store is still over
//!   90 %, the cutoff is read again, fresher;
//! - **before an admission** that would take it over 100 %
//!   ([`Writer::put_room`]), room is made first for what the write adds,
//!   whatever it takes: an asked account is never refused for want of
//!   room. Where nothing is left to forget, the shards give back every
//!   chunk of rows no row holds ([`crate::slab`]), each shard's lock taken
//!   once for it, and not again until a row is let go, as nothing else
//!   empties a chunk; only where the write is still too big for the bound
//!   then is a new account refused, counted, and the ledger told:
//!   readiness is red, naming the part.
//!
//! **The cutoff as readiness reads it** ([`Store::cutoff`]): the age in
//! slots of the freshest write the last one read may forget, plus the
//! slots since. Under [`CUTOFF_LEAST`] the limit keeps less than the chain
//! wrote in the last minute: red `memory_cap_too_small`.

use std::sync::atomic::{AtomicU64, Ordering};

use dad_source::AccountWrite;
use dad_venue::Role;

use crate::api::{Class, Evicted, Freed, Origin, Put, RowId, Store, Swept, Tally, UnitId, Writer};
use crate::fresh::{Seen, Unit, NOT_FILED};
use crate::histogram::{bucket_of, BUCKET_SLOTS, CLASSES, FAR, OWN, STATE, UNIT_ENTRY};
use crate::row::{Flags, State};
use crate::{FAR_AGES, STATE_AGES};

/// **The least cutoff, in slots, that is not red**: a limit that keeps
/// less is too small (`memory_cap_too_small`).
pub const CUTOFF_LEAST: u64 = 150;

/// The cutoff as last read, for any thread.
#[derive(Debug)]
pub(crate) struct Cut {
    /// In slots; `u64::MAX`: never read.
    slots: AtomicU64,
    /// The head when it was read.
    head: AtomicU64,
}

impl Default for Cut {
    fn default() -> Cut {
        Cut {
            slots: AtomicU64::new(u64::MAX),
            head: AtomicU64::new(0),
        }
    }
}

/// **The age in slots of the freshest write a cutoff of `a` buckets may
/// forget**, the head at `head`: what is forgotten is in a bucket `a` or
/// more behind the head's, so its slot is at most the last of the bucket
/// `a` behind, `64 a - 63 + head % 64` slots before the head; 0 where that
/// is the head's own bucket. A far array, which ages eight times as fast,
/// may go at an eighth of it.
pub(crate) fn youngest(a: u64, head: u64) -> u64 {
    a.saturating_mul(BUCKET_SLOTS)
        .saturating_add(head % BUCKET_SLOTS)
        .saturating_sub(BUCKET_SLOTS - 1)
}

impl Store {
    /// **How fresh what the store forgets may be**, in slots: the age of
    /// the freshest write the last cutoff read may forget (counted in the
    /// buckets of 64 slots it is read in, its least in slots), plus the
    /// slots since, so that a store that stopped forgetting reads older
    /// and older; `None` while it never had to forget. Under
    /// [`CUTOFF_LEAST`] the limit is too small.
    pub fn cutoff(&self) -> Option<u64> {
        let slots = self.cut.slots.load(Ordering::Relaxed);
        if slots == u64::MAX {
            return None;
        }
        let since = self
            .head()
            .saturating_sub(self.cut.head.load(Ordering::Relaxed));
        Some(slots.saturating_add(since))
    }

    /// **Whether the state tier has room for what no request asked for**
    /// (the rest of a pool nobody quoted, a pool opened at a write, a
    /// background read): what it holds ([`Store::held`]) under 90 % of its
    /// bound, or no bound. A request's admission does not ask: room is made
    /// for it ([`Writer::put_room`]).
    pub fn room(&self) -> bool {
        let Some(part) = self.rows_part else {
            return true;
        };
        let bound = self.ledger.bound(part);
        bound == u64::MAX || has_room(self.held(), bound)
    }

    /// **Whether the reader behind the requests may read what opens a pool
    /// now**, a mint or what a pool with no state waits for: what the
    /// state tier holds under 99 % of its bound, or no bound.
    ///
    /// Not [`Store::room`]: a sweep cuts the tier to that very mark, and
    /// the next one comes at the bound, so a tier held at its bound is
    /// past it nearly all the time, and what a pool the feed just wrote
    /// misses was not read until a request came. What is asked is of a
    /// pool as fresh as the chain, and what a sweep lets go for it is the
    /// least fresh the store holds.
    pub fn reads_behind(&self) -> bool {
        let Some(part) = self.rows_part else {
            return true;
        };
        let bound = self.ledger.bound(part);
        bound == u64::MAX || u128::from(self.held()) * 100 < u128::from(bound) * 99
    }
}

/// Whether `held` leaves room under `bound`: under 90 % of it.
pub(crate) fn has_room(held: u64, bound: u64) -> bool {
    u128::from(held) * 100 < u128::from(bound) * 90
}

/// What `held` holds over the most that leaves room under `bound`.
pub(crate) fn excess(held: u64, bound: u64) -> u64 {
    let most = (u128::from(bound) * 90).div_ceil(100).saturating_sub(1);
    held.saturating_sub(u64::try_from(most).unwrap_or(u64::MAX))
}

/// What a sweep forgets.
#[derive(Debug, Clone, Copy)]
enum Victim {
    Unit(u32),
    /// What the follower holds of the unit beside its rows.
    State(u32),
    Alone(RowId),
    Far(RowId, u32),
}

impl Writer<'_> {
    /// The state tier's bound, where there is one.
    pub(crate) fn bound(&self) -> Option<u64> {
        let bound = self.store.ledger.bound(self.store.rows_part?);
        (bound != u64::MAX).then_some(bound)
    }

    /// **Forgets, oldest first**, at most `rows` rows unless `admission`:
    /// down to 90 % with `cost` more held, or, for an admission, until
    /// `cost` more fits under the bound.
    pub(crate) fn forget_for(
        &mut self,
        rows: u32,
        cost: u64,
        admission: bool,
        keep: Option<RowId>,
        on_evict: &mut dyn FnMut(Evicted) -> Freed,
    ) -> Swept {
        let mut swept = Swept::default();
        let mut work = 0u32;
        let Some(bound) = self.bound() else {
            return swept;
        };
        self.refile();
        let head = self.store.head.get().unwrap_or(0);
        if self.episode.is_none() {
            let held = self.weigh(admission).saturating_add(cost);
            if held <= bound {
                return swept;
            }
            let less = self.passed(keep);
            let a = self
                .ages
                .cutoff(excess(held, bound), bucket_of(head), &less);
            self.set_cutoff(a, head);
        }
        let mut gave = false;
        loop {
            let held = self.weigh(admission).saturating_add(cost);
            if has_room(held, bound) {
                self.episode = None;
                break;
            }
            if admission && held <= bound {
                break;
            }
            // A state lets no row go, and counts one toward the step.
            if !admission && work >= rows {
                break;
            }
            let a = self.episode.unwrap_or(0);
            match self.next_victim(a, head, keep) {
                Some((victim, evicted)) => {
                    swept.freed += on_evict(evicted).bytes;
                    let (gone, bytes) = self.forget(victim);
                    swept.rows += gone;
                    work = work.saturating_add(gone.max(1));
                    swept.bytes += bytes;
                    swept.evicted += 1;
                }
                None => {
                    let less = self.passed(keep);
                    let again = self
                        .ages
                        .cutoff(excess(held, bound), bucket_of(head), &less);
                    if again >= a {
                        // Nothing that old is left: what the shards hold
                        // and no row needs is given back, once, and not
                        // looked for again until a row is let go.
                        if !gave && !self.bare {
                            gave = true;
                            if self.give_back_all() > 0 {
                                continue;
                            }
                        }
                        break;
                    }
                    self.set_cutoff(again, head);
                }
            }
        }
        let mut deferred = std::mem::take(&mut self.deferred);
        for (class, place, entry) in deferred.drain(..) {
            self.ages.repush(class, place, entry);
        }
        self.deferred = deferred;
        if swept.evicted > 0 {
            if let Some(part) = self.store.rows_part {
                if let Some(oldest) = self.ages.oldest(bucket_of(head)) {
                    self.store.ledger.oldest(part, oldest);
                }
            }
        }
        swept
    }

    /// **What the store holds, as a step weighs it**: for an admission,
    /// the writer's tables charged first, as the forgetting grows them.
    fn weigh(&mut self, admission: bool) -> u64 {
        if admission {
            self.charge_tables();
            #[cfg(test)]
            {
                let rows = self.store.rows_part.map_or(0, |part| {
                    self.store.ledger.report().parts[part.index()].bytes
                });
                self.trace.push((rows, self.store.free_places()));
            }
        }
        self.store.held()
    }

    /// Whether `victim` is the row an admission writes, or the unit whose
    /// own that row is: passed over.
    fn kept(&self, victim: &Victim, keep: Option<RowId>) -> bool {
        let Some(keep) = keep else {
            return false;
        };
        match *victim {
            Victim::Alone(at) | Victim::Far(at, _) => at == keep,
            Victim::Unit(unit) | Victim::State(unit) => self
                .store
                .shards
                .get(keep.shard() as usize)
                .is_some_and(|locked| {
                    locked.read().row(keep.place()).is_some_and(|row| {
                        row.state() != State::Free && row.tenants == 1 && row.unit == unit
                    })
                }),
        }
    }

    /// **What an admission of the row `keep` passes over, as the ages
    /// file it**: the row, where it is filed alone, and the unit whose own
    /// it is, with its state; by class, bucket and bytes, 0 bytes where
    /// there is none. A
    /// cutoff is read without them: else, where they alone are as old as
    /// the excess, nothing else is that old, the same cutoff is read again,
    /// and the admission forgets nothing.
    fn passed(&self, keep: Option<RowId>) -> [(usize, u64, u64); 3] {
        let mut passed = [(OWN, 0, 0); 3];
        let Some(keep) = keep else {
            return passed;
        };
        let Some(locked) = self.store.shards.get(keep.shard() as usize) else {
            return passed;
        };
        let unit = {
            let shard = locked.read();
            let Some(row) = shard.row(keep.place()) else {
                return passed;
            };
            if row.state() == State::Free {
                return passed;
            }
            let seen = Seen::of(row);
            if let Some((class, bucket)) = seen.alone {
                passed[0] = (class, bucket, seen.fig);
            }
            (row.tenants == 1).then_some(row.unit)
        };
        if let Some(u) = unit.and_then(|unit| self.units.get(unit)) {
            if u.filed != NOT_FILED {
                passed[1] = (OWN, u.filed, u.bytes);
                passed[2] = (STATE, u.filed, u.state);
            }
        }
        passed
    }

    fn set_cutoff(&mut self, a: u64, head: u64) {
        self.episode = Some(a);
        self.ages.reset();
        let slots = youngest(a, head);
        self.store
            .cut
            .slots
            .store(slots.min(u64::MAX - 1), Ordering::Relaxed);
        self.store.cut.head.store(head, Ordering::Relaxed);
    }

    /// Whether `entry`, in the list of `class` at `place`, is still what
    /// is filed there: a unit filed at that bucket, or a row filed alone
    /// there in that class.
    fn valid(&self, class: usize, place: u64, entry: u64) -> bool {
        if entry & UNIT_ENTRY != 0 {
            return (class == OWN || class == STATE)
                && self.units.get(entry as u32).is_some_and(|u| {
                    u.filed != NOT_FILED
                        && self.ages.place(u.filed) == place
                        && (class == OWN || u.state > 0)
                });
        }
        self.alone_at(class, place, RowId::from_raw(entry as u32))
            .is_some()
    }

    /// The row `at`, where it is filed alone in `class` at `place`: its
    /// key, slot and unit.
    fn alone_at(
        &self,
        class: usize,
        place: u64,
        at: RowId,
    ) -> Option<(dad_venue::Address, u64, u32)> {
        let locked = self.store.shards.get(at.shard() as usize)?;
        let shard = locked.read();
        let row = shard.row(at.place())?;
        match Seen::of(row).alone {
            Some((c, b)) if c == class && self.ages.place(b) == place => {
                Some((row.key, row.slot, row.unit))
            }
            _ => None,
        }
    }

    /// **The next to forget**, at least `a` old, the oldest first; a unit
    /// used since it was filed is filed again on the way; the row `keep`
    /// and its unit are passed over, their entries filed back at the end.
    fn next_victim(&mut self, a: u64, head: u64, keep: Option<RowId>) -> Option<(Victim, Evicted)> {
        let hb = bucket_of(head);
        loop {
            // The oldest of the three walks; of equal ages, the first of
            // `CLASSES`.
            let mut oldest: Option<(u64, usize)> = None;
            for class in CLASSES {
                if let Some(age) = self.ages.peek(class, hb).filter(|age| *age >= a) {
                    if oldest.is_none_or(|(o, _)| age > o) {
                        oldest = Some((age, class));
                    }
                }
            }
            let (_, class) = oldest?;
            let (place, entry) = self.ages.pop(class)?;
            if entry & UNIT_ENTRY != 0 {
                let unit = entry as u32;
                if !self.valid(class, place, entry) {
                    continue;
                }
                let Some(filed) = self.units.get(unit).map(|u| u.filed) else {
                    continue;
                };
                let Some((fresh, slot)) = self.fresh(unit) else {
                    continue;
                };
                if fresh != filed {
                    // Used since: filed again where it is as fresh.
                    self.unit_set(unit, |_| {});
                    continue;
                }
                let first = self
                    .own_rows(unit)
                    .into_iter()
                    .filter(|(.., far)| !far)
                    .map(|(_, key, ..)| key)
                    .min();
                let Some(key) = first else {
                    continue;
                };
                let (victim, evicted) = if class == STATE {
                    (
                        Victim::State(unit),
                        Evicted {
                            unit: UnitId(unit),
                            key,
                            class: Class::State,
                            age: head.saturating_sub(slot).saturating_mul(STATE_AGES),
                        },
                    )
                } else {
                    (
                        Victim::Unit(unit),
                        Evicted {
                            unit: UnitId(unit),
                            key,
                            class: Class::Own,
                            age: head.saturating_sub(slot),
                        },
                    )
                };
                if self.kept(&victim, keep) {
                    self.deferred.push((class, place, entry));
                    continue;
                }
                return Some((victim, evicted));
            }
            let at = RowId::from_raw(entry as u32);
            let Some((key, slot, unit)) = self.alone_at(class, place, at) else {
                continue;
            };
            if keep == Some(at) {
                self.deferred.push((class, place, entry));
                continue;
            }
            let age = head.saturating_sub(slot);
            return Some(if class == FAR {
                (
                    Victim::Far(at, unit),
                    Evicted {
                        unit: UnitId(unit),
                        key,
                        class: Class::Far,
                        age: age.saturating_mul(FAR_AGES),
                    },
                )
            } else {
                (
                    Victim::Alone(at),
                    Evicted {
                        unit: UnitId::NONE,
                        key,
                        class: Class::Own,
                        age,
                    },
                )
            });
        }
    }

    /// **Lets `victim` go**: the rows and the bytes it freed.
    fn forget(&mut self, victim: Victim) -> (u32, u64) {
        match victim {
            Victim::State(unit) => {
                self.unit_set(unit, |u| u.state = 0);
                (0, 0)
            }
            Victim::Alone(at) => (1, self.release(at)),
            Victim::Far(at, unit) => {
                self.unlink(unit, at);
                (1, self.release(at))
            }
            Victim::Unit(unit) => {
                for row in self.units.take_members(unit) {
                    self.leave(row, unit);
                }
                let rows = self.own_rows(unit);
                let mut bytes = 0;
                for (at, ..) in &rows {
                    bytes += self.release(*at);
                }
                self.unit_set(unit, |u| *u = Unit::EMPTY);
                self.store.uses.clear(unit);
                (rows.len() as u32, bytes)
            }
        }
    }

    /// **`unit` leaves the shared row `at`**: where one unit is left, the
    /// row is that unit's own.
    fn leave(&mut self, at: RowId, unit: u32) {
        let store = self.store;
        let Some(locked) = store.shards.get(at.shard() as usize) else {
            return;
        };
        let mut shard = locked.write();
        let Some(row) = shard.row_mut(at.place()) else {
            return;
        };
        if row.state() == State::Free || row.tenants < 2 {
            return;
        }
        let was = Seen::of(row);
        row.tenants -= 1;
        row.unit ^= unit;
        if row.tenants > 1 {
            return;
        }
        let last = row.unit;
        row.flags.set_class(Class::Own);
        row.filed = self.units.make(last).first;
        self.units.make(last).first = at.raw();
        let now = Seen::of(row);
        self.changed(at, was, now);
        drop(shard);
        self.units.drop_member(last, at);
    }

    /// **Lets the row `at` go**, as evicted; what forgetting it freed.
    fn release(&mut self, at: RowId) -> u64 {
        let store = self.store;
        let Some(locked) = store.shards.get(at.shard() as usize) else {
            return 0;
        };
        let mut shard = locked.write();
        let Some(row) = shard.row(at.place()) else {
            return 0;
        };
        if row.state() == State::Free || row.flags.has(Flags::PINNED) {
            return 0;
        }
        let seen = Seen::of(row);
        let (key, data) = (row.key, row.data_len());
        let (_, tag) = store.locate(&key);
        let Some(found) = shard.find(tag, &key) else {
            return 0;
        };
        if let Some((class, bucket)) = seen.alone {
            self.ages.unfile(class, bucket, seen.fig);
        }
        let freed = shard.release(found);
        self.bare = false;
        let before = shard.bytes();
        let places = shard.give_back();
        let gone = before.saturating_sub(shard.bytes());
        drop(shard);
        drop(freed);
        store.let_go(data);
        store.gave_back(gone, places);
        seen.fig
    }

    /// **Every shard gives back what it no longer needs** at once
    /// ([`crate::slab::Shard::give_back_all`]): where nothing is left to
    /// forget. The bytes given back. Until a row is let go, a look again
    /// finds nothing, and is not made.
    pub(crate) fn give_back_all(&mut self) -> u64 {
        self.bare = true;
        #[cfg(test)]
        {
            self.looks += 1;
        }
        let store = self.store;
        let mut bytes = 0;
        for locked in store.shards.iter() {
            let mut shard = locked.write();
            let before = shard.bytes();
            let places = shard.give_back_all();
            let gone = before.saturating_sub(shard.bytes());
            drop(shard);
            store.gave_back(gone, places);
            bytes += gone;
        }
        bytes
    }

    /// **The lists with too many entries gone stale, made short.**
    pub(crate) fn compact(&mut self) {
        let dirty = self.ages.take_dirty();
        for &(class, place) in &dirty {
            let Some(mut list) = self.ages.take_list(class, place) else {
                continue;
            };
            list.retain(|&entry| self.valid(class, place, entry));
            self.ages.give_list(class, place, list);
        }
        self.ages.give_dirty(dirty);
        self.ages.trim();
    }

    /// See [`Writer::put_room`].
    pub(crate) fn admit_room(
        &mut self,
        w: AccountWrite,
        role: Option<Role>,
        o: Origin,
        on_evict: &mut dyn FnMut(Evicted) -> Freed,
    ) -> Put {
        #[cfg(test)]
        {
            self.asked.clear();
            self.trace.clear();
        }
        let Some(bound) = self.bound() else {
            return self.admit(w, role, o);
        };
        // What calls before left to be filed again is filed, and charged,
        // first: what the write takes is worked out on the ages it is
        // filed into.
        self.refile();
        self.charge_tables();
        // Over the bound already (what a want, or a call before, left),
        // even a write that adds nothing makes room.
        let room = i128::from(bound) - i128::from(self.store.held());
        let (mut cost, mut keep) = match self.admit_within(&w, role, o, Some(room)) {
            Ok(put) => return put,
            Err(asked) => asked,
        };
        // Forgetting files on the way (a shared row handed to the unit
        // left, a unit quoted since, an entry passed over filed back), so
        // what the write takes is worked out again on what each round
        // leaves, charged, and more is forgotten while it asks for more.
        loop {
            #[cfg(test)]
            self.asked.push((cost, keep));
            let forgot = self
                .forget_for(u32::MAX, cost, true, keep, on_evict)
                .evicted;
            self.charge_tables();
            let room = i128::from(bound) - i128::from(self.store.held());
            match self.admit_within(&w, role, o, Some(room)) {
                Ok(put) => return put,
                Err(_) if forgot == 0 => break,
                Err(asked) => (cost, keep) = asked,
            }
        }
        // Nothing is left to forget, and the write does not fit.
        if keep.is_none() {
            Tally::add(&self.store.tally.refused);
            if let Some(part) = self.store.rows_part {
                self.store.ledger.refused(part);
            }
            return Put::Unwanted;
        }
        self.admit(w, role, o)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dad_budget::{Bound, Ledger, Limit, PartSpec, Tier, GIB};
    use dad_source::BalanceWrite;
    use dad_venue::{Address, Role};

    use crate::api::kit::{slot, write, OWNER};
    use crate::histogram::bucket_of;
    use crate::{
        Class, Evicted, Freed, Got, Origin, Put, Store, UnitId, Writer, BALANCES, CUTOFF_LEAST,
        DATA, FAR_AGES, ROWS, STATE_AGES, WAITING,
    };

    /// An account's address, from a number.
    fn acct(n: u32) -> Address {
        let mut k = [0x5a; 32];
        k[..4].copy_from_slice(&n.to_le_bytes());
        Address::new_from_array(k)
    }

    /// A store of `shards` shards whose state tier may hold `state`
    /// bytes, and its ledger.
    fn bounded(state: u64, shards: u32) -> (Store, Arc<Ledger>) {
        let limit = Limit::from_bytes(GIB).unwrap();
        let waiting = WAITING as u64 * size_of::<BalanceWrite>() as u64;
        let filler = PartSpec {
            name: "test.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(limit.budget() - state - waiting),
        };
        let parts = [ROWS, DATA, BALANCES, filler];
        let ledger = Arc::new(Ledger::new(Some(limit), &parts).unwrap().0);
        (Store::new(ledger.clone(), &[OWNER], shards), ledger)
    }

    /// Runs `f` on a store of one shard whose state tier may hold `state`
    /// bytes: the same calls weigh the same on two such stores.
    fn on<R>(state: u64, f: impl FnOnce(&Store, &mut Writer<'_>, &Ledger) -> R) -> R {
        let (store, ledger) = bounded(state, 1);
        let mut w = store.writer().expect("the writer");
        f(&store, &mut w, &ledger)
    }

    /// The state tier's bound.
    fn bound(ledger: &Ledger) -> u64 {
        ledger.bound(ledger.part("store.rows").unwrap())
    }

    /// `key` at `slot`, `len` bytes, a venue's account if `role`, put with
    /// room made first, then a sweep, as the writer's loop does; what went.
    fn feed(
        w: &mut Writer<'_>,
        key: Address,
        at: u64,
        len: usize,
        role: Option<Role>,
        gone: &mut Vec<Evicted>,
    ) -> Put {
        let put = w.put_room(
            write(key, at, &vec![7; len]),
            role,
            Origin::Feed,
            &mut |v| {
                gone.push(v);
                Freed::NOTHING
            },
        );
        w.sweep(4_096, &mut |v| {
            gone.push(v);
            Freed::NOTHING
        });
        put
    }

    fn held(store: &Store, key: Address) -> bool {
        store.get(&key) != Got::NotHeld
    }

    /// **The tier's parts together stay under its bound, a place let go
    /// among them.** A store at its bound is filled with accounts of 16
    /// bytes, then with accounts of 2,000: each large one forgets many
    /// small ones, whose places are let go and not given again while the
    /// store holds fewer, larger accounts. After every admission and every
    /// sweep the ledger's sum of the tier's parts (rows, the places let go
    /// with them, and data) is at most the bound, while more than a
    /// thousand places are free.
    ///
    /// Red: a free place counted as room (the sum over the bound by the
    /// free places' rows).
    #[test]
    fn the_tiers_parts_together_stay_under_its_bound_with_places_let_go() {
        let (store, ledger) = bounded(1 << 20, 4);
        let mut w = store.writer().unwrap();
        let mut gone = Vec::new();
        let most = bound(&ledger);
        let mut free_most = 0;
        let mut n = 0u32;
        for (count, len) in [(12_000u32, 16usize), (2_000, 2_000)] {
            for _ in 0..count {
                let at = 1_000_000 + u64::from(n / 8);
                w.slot(&slot(at));
                let put = feed(&mut w, acct(n), at, len, Some(Role::Pool), &mut gone);
                assert_ne!(put, Put::Unwanted, "account {n} refused");
                let sum = ledger.state_bytes();
                assert!(
                    sum <= most,
                    "account {n}: the tier holds {sum} of {most}, {} places free",
                    store.free_places()
                );
                free_most = free_most.max(store.free_places());
                n += 1;
            }
        }
        assert!(free_most > 1_000, "{free_most} places free at most");
        assert!(held(&store, acct(n - 1)), "the newest is held");
    }

    /// **A store whose tier is cut under what its rows' structures hold
    /// admits a new pool**: 40,000 accounts of 16 bytes made the chunks of
    /// rows and the tables of keys of four shards; the tier is cut to half
    /// of those structures; the next pool written forgets the accounts,
    /// the chunks no row holds are given back, and the pool is admitted,
    /// the tier's parts under the bound, nothing refused.
    ///
    /// Red (no chunk given back): every account forgotten and the pool
    /// refused, the structures still over the bound.
    #[test]
    fn a_store_cut_under_its_rows_structures_admits_a_new_pool() {
        let (store, ledger) = bounded(8 << 20, 4);
        let limit = Limit::from_bytes(GIB).unwrap();
        let mut w = store.writer().unwrap();
        let mut gone = Vec::new();
        for n in 0..40_000u32 {
            let at = 1_000_000 + u64::from(n / 8);
            w.slot(&slot(at));
            let put = feed(&mut w, acct(n), at, 16, Some(Role::Pool), &mut gone);
            assert_ne!(put, Put::Unwanted);
        }
        assert!(gone.is_empty(), "under its bound, nothing goes");
        let structures = w.structure_bytes();
        assert!(structures > 3 << 20, "{structures}");
        let over = store.held() - structures / 2;
        ledger.resident(limit.bytes() * 95 / 100 + over);
        assert_eq!(bound(&ledger), structures / 2);
        let at = 1_000_000 + 40_000 / 8;
        let put = feed(&mut w, acct(1 << 30), at, 64, Some(Role::Pool), &mut gone);
        let report = ledger.report();
        let rows = &report.parts[ledger.part("store.rows").unwrap().index()];
        assert_ne!(put, Put::Unwanted, "the pool refused: {rows:?}");
        assert!(held(&store, acct(1 << 30)));
        assert_eq!(rows.refused, 0);
        assert!(ledger.state_bytes() <= bound(&ledger));
        assert!(
            w.structure_bytes() <= structures / 2,
            "{}",
            w.structure_bytes()
        );
    }

    /// The places on the shards' free lists, all of them.
    fn free_in_shards(store: &Store) -> u64 {
        store
            .shards
            .iter()
            .map(|s| u64::from(s.read().free_count()))
            .sum()
    }

    /// **Under turnover, a chunk no row holds is given back while old rows
    /// are still left to forget**: one shard of 4,096 accounts of 16 bytes,
    /// the tier then cut to what it holds, and accounts of 2,000 bytes
    /// come, each forgetting the oldest small ones. Once half the shard's
    /// places were let go, the chunks they emptied are given back: the
    /// structures shrink, room is made by them and not only by forgetting,
    /// and the places counted free are those the shards' lists hold.
    ///
    /// Red (no giving back at a row let go by a sweep): 8 small accounts
    /// held of 4,096, all but those forgotten before the store gives back
    /// with nothing left to forget. Red (the places given back not taken
    /// off the count of free ones): more places counted free than the
    /// lists hold.
    #[test]
    fn under_turnover_the_chunks_emptied_are_given_back() {
        let (store, ledger) = bounded(8 << 20, 1);
        let limit = Limit::from_bytes(GIB).unwrap();
        let mut w = store.writer().unwrap();
        let mut gone = Vec::new();
        for n in 0..4_096u32 {
            let at = 1_000_000 + u64::from(n);
            w.slot(&slot(at));
            let put = feed(&mut w, acct(n), at, 16, Some(Role::Pool), &mut gone);
            assert_ne!(put, Put::Unwanted);
        }
        assert!(gone.is_empty());
        let peak = w.structure_bytes();
        ledger.resident(limit.bytes() * 95 / 100);
        let unbound = bound(&ledger);
        ledger.resident(limit.bytes() * 95 / 100 + unbound - store.held());
        assert_eq!(bound(&ledger), store.held());
        for n in 0..60u32 {
            let at = 1_010_000 + u64::from(n);
            w.slot(&slot(at));
            let put = feed(
                &mut w,
                acct(1 << 20 | n),
                at,
                2_000,
                Some(Role::Pool),
                &mut gone,
            );
            assert_ne!(put, Put::Unwanted, "large account {n} refused");
            assert_eq!(store.free_places(), free_in_shards(&store), "account {n}");
        }
        let small = (0..4_096u32).filter(|n| held(&store, acct(*n))).count();
        // Half the places let go, the chunks they emptied were given
        // back, and the large accounts fit in what that made: about half
        // the small ones are still held, not a handful.
        assert!(small >= 2_000, "{small} small accounts held");
        assert!(
            w.structure_bytes() < peak,
            "{} of {peak}",
            w.structure_bytes()
        );
        assert!(ledger.state_bytes() <= bound(&ledger));
    }

    /// **Rows wanted and let go by what wanted them give their chunks
    /// back**: 4,096 rows of one shard wanted for reads that never came,
    /// each then unwanted. The chunks they emptied are given back as they
    /// go, and the places counted free are those the shard's list holds.
    ///
    /// Red (no giving back at an unwant): the structures as large as at
    /// the peak.
    #[test]
    fn rows_wanted_then_let_go_give_their_chunks_back() {
        let (store, _ledger) = bounded(8 << 20, 1);
        let mut w = store.writer().unwrap();
        for n in 0..4_096u32 {
            w.want(acct(n), UnitId::NONE, Class::Own);
        }
        let peak = w.structure_bytes();
        for n in 0..4_096u32 {
            w.unwant(&acct(n));
            assert_eq!(store.free_places(), free_in_shards(&store), "row {n}");
        }
        assert!(
            w.structure_bytes() < peak / 4,
            "{} of {peak}",
            w.structure_bytes()
        );
    }

    /// **Over its bound with nothing left to forget, the shards are
    /// looked at once**, not at every call: a store of four shards cut
    /// under what it holds with no row at all forgets every row and looks
    /// once; ten more sweeps and refused admissions take no shard's lock
    /// for it; a row let go (one wanted, then unwanted) makes the next
    /// call look again, once.
    ///
    /// Red (a look at every call that finds nothing to forget): three
    /// looks in the first admission and its sweep. Red (a row let go not
    /// heard): no look again after it.
    #[test]
    fn with_nothing_left_to_forget_the_shards_are_looked_at_once_until_a_row_goes() {
        let (store, ledger) = bounded(8 << 20, 4);
        let limit = Limit::from_bytes(GIB).unwrap();
        let mut w = store.writer().unwrap();
        let mut gone = Vec::new();
        for n in 0..256u32 {
            let at = 1_000_000 + u64::from(n);
            w.slot(&slot(at));
            feed(&mut w, acct(n), at, 16, Some(Role::Pool), &mut gone);
        }
        assert!(gone.is_empty());
        assert_eq!(w.looks, 0);
        ledger.resident(limit.bytes() * 95 / 100);
        let unbound = bound(&ledger);
        ledger.resident(limit.bytes() * 95 / 100 + unbound - 1);
        let at = 1_000_300;
        w.slot(&slot(at));
        feed(&mut w, acct(1 << 20), at, 16, Some(Role::Pool), &mut gone);
        assert_eq!(gone.len(), 256, "every row forgotten");
        assert_eq!(w.looks, 1);
        for n in 1..=10u32 {
            feed(
                &mut w,
                acct(1 << 20 | n),
                at,
                16,
                Some(Role::Pool),
                &mut gone,
            );
            w.sweep(4_096, &mut |_| Freed::NOTHING);
        }
        assert_eq!(w.looks, 1, "nothing let go since the look");
        w.want(acct(1 << 21), UnitId::NONE, Class::Own);
        w.unwant(&acct(1 << 21));
        w.sweep(4_096, &mut |_| Freed::NOTHING);
        w.sweep(4_096, &mut |_| Freed::NOTHING);
        assert_eq!(w.looks, 2, "a row let go: one look again");
    }

    /// **A row a sweep lets go makes the shards looked at again**: the
    /// store cut under what it holds with no row at all looks once; the
    /// bound raised, one account is admitted with nothing forgotten and
    /// no look; cut again, a sweep forgets it, and with nothing left to
    /// forget the shards are looked at once more.
    ///
    /// Red (a row let go by a sweep not heard): no look after it.
    #[test]
    fn a_row_a_sweep_lets_go_makes_the_shards_looked_at_again() {
        let (store, ledger) = bounded(8 << 20, 4);
        let limit = Limit::from_bytes(GIB).unwrap();
        let mut w = store.writer().unwrap();
        let mut gone = Vec::new();
        for n in 0..64u32 {
            let at = 1_000_000 + u64::from(n);
            w.slot(&slot(at));
            feed(&mut w, acct(n), at, 16, Some(Role::Pool), &mut gone);
        }
        // Cut to what is held, then under it by all but a byte.
        let cut = |ledger: &Ledger| {
            ledger.resident(limit.bytes() * 95 / 100);
            let held = bound(ledger);
            ledger.resident(limit.bytes() * 95 / 100 + held - 1);
        };
        cut(&ledger);
        let at = 1_000_100;
        w.slot(&slot(at));
        feed(&mut w, acct(1 << 20), at, 16, Some(Role::Pool), &mut gone);
        assert_eq!(
            (gone.len(), w.looks),
            (64, 1),
            "every row forgotten, one look"
        );
        ledger.resident(limit.bytes() / 2);
        assert!(bound(&ledger) > store.held() + (1 << 10), "raised");
        let at = 1_000_200;
        w.slot(&slot(at));
        let put = feed(&mut w, acct(1 << 21), at, 16, Some(Role::Pool), &mut gone);
        assert_ne!(put, Put::Unwanted);
        assert_eq!(
            (gone.len(), w.looks),
            (64, 1),
            "admitted, nothing forgotten"
        );
        cut(&ledger);
        w.sweep(4_096, &mut |v| {
            gone.push(v);
            Freed::NOTHING
        });
        assert_eq!(gone.len(), 65, "the row forgotten by the sweep");
        assert_eq!(w.looks, 2, "a row let go: one look again");
    }

    /// **Where nothing is left to forget, every chunk no row holds is
    /// given back**, however few places were let go since the shard last
    /// looked: one shard of 4,096 accounts, eight in each chunk of 64 the
    /// freshest, is cut under half its structures. The old go first and
    /// the shard looks once they are half its places, with a fresh row in
    /// every chunk: nothing to give back. Then the fresh go, too few since
    /// that look for another, and the new pool is admitted only by the
    /// shard giving back at once.
    ///
    /// Red (no giving back where nothing is left): the pool refused.
    #[test]
    fn with_nothing_left_to_forget_every_chunk_no_row_holds_is_given_back() {
        let (store, ledger) = bounded(8 << 20, 1);
        let limit = Limit::from_bytes(GIB).unwrap();
        let mut w = store.writer().unwrap();
        let mut gone = Vec::new();
        w.slot(&slot(1_000_200));
        for n in 0..4_096u32 {
            let at = if n % 64 < 8 { 1_000_100 } else { 1_000_000 } + u64::from(n / 512);
            let put = feed(&mut w, acct(n), at, 16, Some(Role::Pool), &mut gone);
            assert_ne!(put, Put::Unwanted);
        }
        assert!(gone.is_empty());
        let structures = w.structure_bytes();
        ledger.resident(limit.bytes() * 95 / 100 + store.held() - structures / 2);
        let put = feed(
            &mut w,
            acct(1 << 30),
            1_000_200,
            64,
            Some(Role::Pool),
            &mut gone,
        );
        assert_ne!(
            put,
            Put::Unwanted,
            "the pool refused: {} of {} held",
            store.held(),
            bound(&ledger)
        );
        assert!(held(&store, acct(1 << 30)));
        assert!(ledger.state_bytes() <= bound(&ledger));
    }

    /// Fills a store of one shard whose state tier may hold `state` bytes
    /// with accounts of 16 bytes, one a slot, each put with room made and
    /// no sweep after, up to and with account `last`; where none is
    /// named, the first whose shard has no place left for it and takes a
    /// chunk of rows from the allocator. That account's number, what the
    /// tier counted before it and after it, how many were forgotten for
    /// it, the places free after it, the numbers of the accounts
    /// forgotten, and whether that account is held. Nothing is forgotten
    /// for an account before it.
    fn filled_to(state: u64, last: Option<u32>) -> (u32, u64, u64, usize, u64, Vec<u32>, bool) {
        on(state, |store, w, ledger| {
            assert_eq!(bound(ledger), state);
            let chunk = (crate::slab::CHUNK * size_of::<crate::row::Row>()) as u64;
            let mut gone = Vec::new();
            for n in 0..512u32 {
                let at = 1_000_000 + 8 * u64::from(n);
                w.slot(&slot(at));
                let before = ledger.state_bytes();
                let put = w.put_room(
                    write(acct(n), at, &[7; 16]),
                    Some(Role::Pool),
                    Origin::Feed,
                    &mut |v| {
                        gone.push(v);
                        Freed::NOTHING
                    },
                );
                assert_ne!(put, Put::Unwanted, "account {n} refused");
                let after = ledger.state_bytes();
                let earlier = match last {
                    Some(last) => n < last,
                    None => after - before < chunk,
                };
                if earlier {
                    assert!(gone.is_empty(), "account {n}: forgotten for");
                    continue;
                }
                return (
                    n,
                    before,
                    after,
                    gone.len(),
                    store.free_places(),
                    (0..n)
                        .filter(|k| gone.iter().any(|v| v.key == acct(*k)))
                        .collect(),
                    held(store, acct(n)),
                );
            }
            panic!("no chunk taken in 512 accounts");
        })
    }

    /// **A place the shard must take from the allocator is part of what
    /// an account costs to admit.** A store of one shard is filled, an
    /// account a bucket, to where the shard has no place left: the next
    /// account takes its 16 bytes and a chunk of rows. With room for
    /// both it is admitted and nothing is forgotten. At a bound one byte
    /// under what the tier counts with both, the bytes alone would fit
    /// and the chunk does not: the least fresh are forgotten first, the
    /// account takes a place they let go, no chunk is taken, and the tier
    /// counts less than it did before the account. The least fresh are
    /// counted by buckets of 64 slots: those forgotten are all of the
    /// oldest bucket, eight accounts, and no account of a fresher bucket
    /// goes. Within the bucket the last filed goes first, so the bucket's
    /// first accounts, the oldest by slot, are among those kept: to the
    /// store they are as fresh as the five forgotten. The least bound at
    /// which nothing is forgotten is less than a chunk over what the tier
    /// then counts, and eight bytes under it room is made.
    ///
    /// Red: a place costed at nothing (the chunk is taken with no room
    /// made, and the tier counts a byte more than its bound); the walk
    /// taking from the bucket after the one it is at (accounts of a
    /// fresher bucket forgotten while the oldest stays whole).
    #[test]
    fn a_place_the_shard_must_take_is_weighed_before_an_account_is_admitted() {
        let chunk = (crate::slab::CHUNK * size_of::<crate::row::Row>()) as u64;
        let bytes = crate::data_bytes(16);
        // With room for all of it: what the account and its chunk take.
        let (n, before, after, forgotten, free, _, newest) = filled_to(1 << 20, None);
        assert_eq!(after - before, chunk + bytes, "account {n}");
        assert_eq!((forgotten, free, newest), (0, 0, true));
        // One byte less than both: the chunk does not fit, and room is
        // made first, of the less fresh half.
        let bound = after - 1;
        assert!(before + bytes < bound, "the bytes alone fit");
        let (_, was, now, forgotten, free, gone, newest) = filled_to(bound, Some(n));
        assert_eq!(was, before);
        assert!(
            now <= bound,
            "the tier holds {now} of {bound} after the admission"
        );
        assert!(forgotten > 0, "nothing forgotten: {now} of {bound}");
        assert!(now < before, "{now} counted, {before} before the account");
        assert_eq!(
            now,
            before + bytes - forgotten as u64 * bytes,
            "no chunk taken, {forgotten} forgotten"
        );
        assert_eq!(free, forgotten as u64 - 1, "it took a place let go");
        assert_eq!(gone.len(), forgotten, "every one forgotten is an account");
        let bucket = |k: u32| (1_000_000 + 8 * u64::from(k)) / crate::BUCKET_SLOTS;
        assert!(
            gone.iter().all(|k| bucket(*k) == bucket(0)),
            "forgotten {gone:?}: all of the oldest bucket, accounts 0 to 7"
        );
        assert!(newest);
        // The least bound that forgets nothing, and eight bytes under it.
        let least = (after..after + chunk)
            .step_by(8)
            .find(|bound| filled_to(*bound, Some(n)).3 == 0)
            .expect("a bound less than a chunk over what is counted");
        assert_eq!(
            filled_to(least, Some(n)),
            (n, before, after, 0, 0, Vec::new(), true)
        );
        let (_, _, now, forgotten, ..) = filled_to(least - 8, Some(n));
        assert!(forgotten > 0 && now <= least - 8, "{now} of {}", least - 8);
    }

    /// **Past its limit, a store admits the next account, stays under its
    /// bound, and keeps the freshest.** A thousand venue accounts of 4,000
    /// bytes, eight a bucket, into a store that holds about two hundred:
    /// each is admitted (a curve no pool was opened from among them), what
    /// the store holds is under its bound after every admission and every
    /// sweep, nothing is refused, and what is left is the freshest, to the
    /// bucket: no account forgotten is of a fresher bucket than one held.
    #[test]
    fn past_its_limit_a_store_admits_the_next_account_stays_under_and_keeps_the_freshest() {
        let (store, ledger) = bounded(1 << 20, 4);
        let mut w = store.writer().unwrap();
        let mut gone = Vec::new();
        let base = 1_000_000;
        let most = bound(&ledger);
        let mut late = 0;
        for n in 0..1_000u32 {
            let at = base + 8 * u64::from(n);
            w.slot(&slot(at));
            let data = vec![7; 4_000];
            let put = w.put_room(
                write(acct(n), at, &data),
                Some(Role::Pool),
                Origin::Feed,
                &mut |v| {
                    // Room is made before the account is put: it is not
                    // held yet, and the store is under its bound.
                    late += u32::from(held(&store, acct(n)) || store.held() > most);
                    gone.push(v);
                    Freed::NOTHING
                },
            );
            w.sweep(4_096, &mut |v| {
                gone.push(v);
                Freed::NOTHING
            });
            assert!(matches!(put, Put::New(_)), "account {n}: {put:?}");
            assert!(held(&store, acct(n)), "account {n} is held at once");
            assert!(
                store.held() <= bound(&ledger),
                "account {n}: {} over {}",
                store.held(),
                bound(&ledger)
            );
        }
        assert_eq!(late, 0, "room made after the account was put");
        assert_eq!(store.counts().refused, 0);
        assert_eq!(ledger.report().refusing().count(), 0);
        let bucket = |n: u32| bucket_of(base + 8 * u64::from(n));
        let kept: Vec<u32> = (0..1_000).filter(|n| held(&store, acct(*n))).collect();
        let lost: Vec<u32> = (0..1_000).filter(|n| !held(&store, acct(*n))).collect();
        assert!(
            kept.len() > 150 && lost.len() > 700,
            "{} {}",
            kept.len(),
            lost.len()
        );
        let freshest_lost = lost.iter().map(|n| bucket(*n)).max().unwrap();
        let oldest_kept = kept.iter().map(|n| bucket(*n)).min().unwrap();
        assert!(
            freshest_lost <= oldest_kept,
            "{freshest_lost} {oldest_kept}"
        );
        assert_eq!(gone.len(), lost.len());
        assert!(gone
            .iter()
            .all(|v| v.unit == UnitId::NONE && v.class == Class::Own));
    }

    /// **Accounts of 72 bytes and of a mebibyte never take a store of 64
    /// MiB past its bound**, swept only every sixteenth event: each
    /// admission makes its own room first.
    #[test]
    fn small_and_mebibyte_accounts_never_take_the_store_past_its_bound() {
        let (store, ledger) = bounded(64 << 20, 4);
        let mut w = store.writer().unwrap();
        let mut over = 0;
        let mut forgot = 0;
        let most = bound(&ledger);
        for n in 0..400u32 {
            let at = 5_000_000 + u64::from(n);
            w.slot(&slot(at));
            let len = if n % 2 == 0 { 72 } else { 1 << 20 };
            let put = w.put_room(
                write(acct(n), at, &vec![1; len]),
                Some(Role::Pool),
                Origin::Feed,
                &mut |_| {
                    over += u32::from(held(&store, acct(n)) || store.held() > most);
                    forgot += 1;
                    Freed::NOTHING
                },
            );
            assert!(matches!(put, Put::New(_)));
            if store.held() > bound(&ledger) {
                over += 1;
            }
            if n % 16 == 15 {
                w.sweep(4_096, &mut |_| {
                    forgot += 1;
                    Freed::NOTHING
                });
            }
        }
        assert_eq!(over, 0, "admissions past the bound");
        assert!(forgot > 100, "{forgot}");
    }

    /// The setup of a quiet pool quoted lately and a noisy account nobody
    /// reads: pool 1 (two own accounts of 64 KiB) written at 10,000, the
    /// noisy account at 90,000, 95,000 and 99,000, another account at the
    /// head, 100,000.
    fn quiet_and_noisy(w: &mut Writer<'_>) {
        let pool = UnitId(1);
        for k in [acct(1), acct(2)] {
            w.want(k, pool, Class::Own);
            w.put(write(k, 10_000, &vec![1; 64 << 10]), None, Origin::Feed);
        }
        for at in [90_000, 95_000, 99_000] {
            w.put(
                write(acct(3), at, &vec![3; 64 << 10]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
        w.slot(&slot(100_000));
        w.put(
            write(acct(4), 100_000, &vec![4; 64 << 10]),
            Some(Role::Pool),
            Origin::Feed,
        );
    }

    /// **A quiet pool quoted lately outlives a noisy account nobody
    /// reads**, and nothing fresher than the cutoff goes. The pool, last
    /// written 90,000 slots ago, is filed as that old, and the cutoff first
    /// read is its age; the sweep finds it quoted at the head, files it
    /// again as fresh, reads the cutoff again (the noisy account's age, a
    /// thousand slots), and forgets the noisy account. Its age is no
    /// fresher than the cutoff the store says.
    #[test]
    fn a_quiet_pool_quoted_lately_outlives_a_noisy_account_nobody_reads() {
        let held_all = on(1 << 28, |store, w, _| {
            quiet_and_noisy(w);
            store.held()
        });
        on(held_all - 1, |store, w, ledger| {
            quiet_and_noisy(w);
            assert!(store.held() > bound(ledger));
            assert!(store.used(UnitId(1)), "a quote through pool 1");
            let mut gone = Vec::new();
            w.sweep(4_096, &mut |v| {
                gone.push(v);
                Freed::NOTHING
            });
            assert_eq!(gone.len(), 1, "{gone:?}");
            assert_eq!((gone[0].unit, gone[0].key), (UnitId::NONE, acct(3)));
            assert!(held(store, acct(1)) && held(store, acct(2)) && held(store, acct(4)));
            let cutoff = store.cutoff().unwrap();
            // Sixteen buckets back, the head 32 slots into its own.
            assert_eq!(cutoff, 16 * 64 + 32 - 63);
            assert!(cutoff >= CUTOFF_LEAST);
            let age = gone[0].age;
            assert!(age >= cutoff, "{age} fresher than the cutoff {cutoff}");
            assert!(store.held() * 100 < bound(ledger) * 90);
        });
    }

    /// **A unit is stamped once a bucket of 64 slots**, however often it
    /// is quoted: ten thousand quotes, one store; one more in the next
    /// bucket. Nothing for a unit the store has no account of, nor before
    /// the slot lane's first slot.
    #[test]
    fn a_unit_is_stamped_once_a_bucket_however_often_it_is_quoted() {
        let (store, _) = bounded(1 << 28, 4);
        let mut w = store.writer().unwrap();
        w.want(acct(1), UnitId(5), Class::Own);
        assert!(!store.used(UnitId(5)), "no head yet");
        w.slot(&slot(1_000));
        assert!(!store.used(UnitId(crate::UNITS)), "no unit numbered so");
        let stored = (0..10_000).filter(|_| store.used(UnitId(5))).count();
        assert_eq!(stored, 1);
        w.slot(&slot(1_023));
        assert!(!store.used(UnitId(5)), "still bucket 15");
        w.slot(&slot(1_024));
        let stored = (0..10_000).filter(|_| store.used(UnitId(5))).count();
        assert_eq!(stored, 1, "bucket 16");
    }

    /// The pools of the next two tests, at the head 100,000 (bucket
    /// 1,562): pool 1's own account 1,000 slots old (16 buckets), its two
    /// far arrays 500 (8 buckets, 64 as a far array ages); pool 2's own
    /// account 3,000 (47 buckets); a mint both read, older than all.
    fn two_pools(w: &mut Writer<'_>) {
        w.slot(&slot(100_000));
        let put = |w: &mut Writer<'_>, n: u32, unit: u32, class: Class, at: u64| {
            w.want(acct(n), UnitId(unit), class);
            w.put(write(acct(n), at, &vec![1; 2_000]), None, Origin::Feed);
        };
        put(w, 1, 1, Class::Own, 99_000);
        put(w, 2, 1, Class::Far, 99_500);
        put(w, 3, 1, Class::Far, 99_500);
        put(w, 4, 2, Class::Own, 97_000);
        put(w, 9, 1, Class::Own, 50_000);
        w.want(acct(9), UnitId(2), Class::Own);
    }

    /// **Far arrays go before pools**: a far array 8 buckets old ages as 64,
    /// older than a pool 47 buckets old, which goes before one 16 buckets
    /// old. A pool whose far arrays went is still held.
    #[test]
    fn far_arrays_go_before_pools() {
        let (store, _) = bounded(1, 4);
        let mut w = store.writer().unwrap();
        two_pools(&mut w);
        let mut gone = Vec::new();
        w.sweep(2, &mut |v| {
            gone.push((v.unit, v.key, v.class, v.age));
            Freed::NOTHING
        });
        let far = 500 * FAR_AGES;
        gone.sort_by_key(|v| v.1);
        assert_eq!(
            gone,
            [
                (UnitId(1), acct(2), Class::Far, far),
                (UnitId(1), acct(3), Class::Far, far)
            ]
        );
        assert!(held(&store, acct(1)), "pool 1, narrowed, is held");
        let mut next = Vec::new();
        w.sweep(4_096, &mut |v| {
            next.push((v.unit, v.age));
            Freed::NOTHING
        });
        assert_eq!(next, [(UnitId(2), 3_000), (UnitId(1), 1_000)]);
    }

    /// **Far arrays, then states, then pools**: what a follower holds of
    /// each pool beside its rows ages twice as fast as the pool, a far
    /// array eight times. A pool 16 buckets old loses its far arrays (8
    /// buckets, 64 as they age), then its state (32), then itself (16);
    /// the state of a pool 47 buckets old (94) goes first of all, the
    /// pool itself (47) before the younger pool's state. A state lets no
    /// row go, counts one toward a step, and is what the follower says it
    /// freed; told again, it is filed again; a unit gone whole takes its
    /// state with it (red: states filed in the class of units, or not
    /// filed).
    #[test]
    fn far_arrays_then_states_then_pools() {
        let (store, _) = bounded(1, 4);
        let mut w = store.writer().unwrap();
        two_pools(&mut w);
        w.state(UnitId(1), 700);
        w.state(UnitId(2), 900);
        let mut gone = Vec::new();
        let step = |w: &mut Writer<'_>, rows: u32, gone: &mut Vec<(UnitId, Class, u64)>| {
            w.sweep(rows, &mut |v| {
                gone.push((v.unit, v.class, v.age));
                Freed {
                    bytes: if v.class == Class::State { 1 } else { 0 },
                }
            })
        };
        let swept = step(&mut w, 1, &mut gone);
        assert_eq!((swept.rows, swept.evicted, swept.freed), (0, 1, 1));
        assert!(held(&store, acct(4)), "a state lets no row go");
        step(&mut w, 2, &mut gone);
        step(&mut w, 1, &mut gone);
        // Told again before the sweep reaches it: filed again.
        w.state(UnitId(1), 0);
        w.state(UnitId(1), 800);
        step(&mut w, 1, &mut gone);
        step(&mut w, 1, &mut gone);
        let far = 500 * FAR_AGES;
        assert_eq!(
            gone,
            [
                (UnitId(2), Class::State, 3_000 * STATE_AGES),
                (UnitId(1), Class::Far, far),
                (UnitId(1), Class::Far, far),
                (UnitId(2), Class::Own, 3_000),
                (UnitId(1), Class::State, 1_000 * STATE_AGES),
                (UnitId(1), Class::Own, 1_000),
            ]
        );
        assert_eq!(store.keys(), Vec::<Address>::new());
        // A unit gone whole took its state: a pool that comes again in
        // its number has none until told.
        w.want(acct(1), UnitId(1), Class::Own);
        w.put(write(acct(1), 100_000, &[1; 8]), None, Origin::Feed);
        let mut after = Vec::new();
        step(&mut w, 4_096, &mut after);
        assert_eq!(after, [(UnitId(1), Class::Own, 0)]);
    }

    /// **Of what is equally old, a far array goes first, then a state, then
    /// a pool**: what is cheapest to have again first. At the head 100,000
    /// (bucket 1,562), pool 1's far array is 4 buckets old and ages as 32,
    /// pool 2's state, its pool 16 buckets old, as 32, and pool 3 is 32
    /// buckets old; pool 1 itself is 2 buckets old (red: a state before a
    /// far array as old).
    #[test]
    fn of_what_is_equally_old_a_far_array_goes_first_then_a_state_then_a_pool() {
        let (store, _) = bounded(1, 4);
        let mut w = store.writer().unwrap();
        w.slot(&slot(100_000));
        let put = |w: &mut Writer<'_>, n: u32, unit: u32, class: Class, at: u64| {
            w.want(acct(n), UnitId(unit), class);
            w.put(write(acct(n), at, &vec![1; 2_000]), None, Origin::Feed);
        };
        put(&mut w, 1, 1, Class::Own, 99_900);
        put(&mut w, 2, 1, Class::Far, 99_744);
        put(&mut w, 4, 2, Class::Own, 99_000);
        put(&mut w, 5, 3, Class::Own, 97_952);
        w.state(UnitId(2), 700);
        let mut gone = Vec::new();
        for _ in 0..3 {
            w.sweep(1, &mut |v| {
                gone.push((v.unit, v.class));
                Freed {
                    bytes: u64::from(v.class == Class::State),
                }
            });
        }
        assert_eq!(
            gone,
            [
                (UnitId(1), Class::Far),
                (UnitId(2), Class::State),
                (UnitId(3), Class::Own)
            ]
        );
    }

    /// **A shared account leaves with its last pool**: the mint both pools
    /// read stays when the first goes, the second's own; it goes with the
    /// second.
    #[test]
    fn a_shared_account_leaves_with_its_last_pool() {
        let (store, _) = bounded(1, 4);
        let mut w = store.writer().unwrap();
        two_pools(&mut w);
        let mut gone = Vec::new();
        // The far arrays, then pool 2 (one row).
        let swept = w.sweep(3, &mut |v| {
            gone.push(v.unit);
            Freed::NOTHING
        });
        assert_eq!((swept.rows, gone[2]), (3, UnitId(2)));
        assert!(held(&store, acct(9)), "pool 1 still reads the mint");
        let swept = w.sweep(1, &mut |v| {
            gone.push(v.unit);
            Freed::NOTHING
        });
        assert_eq!((swept.rows, gone[3]), (2, UnitId(1)), "pool 1 and the mint");
        assert!(!held(&store, acct(9)) && !held(&store, acct(1)));
        assert_eq!(store.keys(), Vec::<Address>::new());
    }

    /// The pools of the next test: twenty, each one own account of 8,000
    /// bytes, a bucket apart.
    fn twenty_pools(w: &mut Writer<'_>) {
        w.slot(&slot(200_000));
        for n in 0..20u32 {
            w.want(acct(n), UnitId(n), Class::Own);
            let at = 100_000 + 64 * u64::from(n);
            w.put(write(acct(n), at, &vec![1; 8_000]), None, Origin::Feed);
        }
    }

    /// **Two pools at the margin do not thrash.** A store just big enough
    /// for twenty pools admits a twenty-first: it forgets the oldest down to
    /// 90 % of its bound. The oldest asked for again comes back with no
    /// account forgotten, and the two written in turn a hundred times
    /// forget nothing.
    #[test]
    fn two_pools_at_the_margin_do_not_thrash() {
        let full = on(1 << 28, |store, w, _| {
            twenty_pools(w);
            store.held()
        });
        on(full + 4_000, |store, w, ledger| {
            twenty_pools(w);
            let mut gone = Vec::new();
            let pool = |w: &mut Writer<'_>, n: u32, at: u64, gone: &mut Vec<Evicted>| {
                w.want(acct(n), UnitId(n), Class::Own);
                feed(w, acct(n), at, 8_000, None, gone)
            };
            assert!(matches!(pool(w, 20, 200_000, &mut gone), Put::New(_)));
            assert!(gone.len() >= 2, "{gone:?}");
            assert!(store.held() * 100 < bound(ledger) * 90);
            assert!(!held(store, acct(0)));
            let first = gone.len();
            assert!(matches!(pool(w, 0, 200_001, &mut gone), Put::New(_)));
            for n in 0..100u64 {
                pool(w, if n % 2 == 0 { 20 } else { 0 }, 200_002 + n, &mut gone);
            }
            assert_eq!(gone.len(), first, "{:?}", &gone[first..]);
        });
    }

    /// The setup of the next test: the head 21 slots into bucket 1,000,
    /// less `less`; an account of a mebibyte 150 slots before it, the last
    /// slot of bucket 997; ten accounts at the head.
    fn edge(w: &mut Writer<'_>, less: u64) {
        let head = 64 * 1_000 + 21 - less;
        w.slot(&slot(head));
        w.put(
            write(acct(0), 64 * 998 - 1, &vec![1; 1 << 20]),
            Some(Role::Pool),
            Origin::Feed,
        );
        for n in 1..=10 {
            w.put(
                write(acct(n), head, &[2; 4_000]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
    }

    /// **The cutoff is said in slots, at its edge**: a store that must
    /// forget an account written 149 slots ago says a cutoff of 149, under
    /// [`CUTOFF_LEAST`]; one that forgets the same account written 150
    /// slots ago says 150. Either goes three buckets back.
    #[test]
    fn the_cutoff_says_the_freshest_write_it_may_forget_in_slots() {
        for (less, age) in [(1, 149), (0, 150)] {
            let all = on(1 << 28, |store, w, _| {
                edge(w, less);
                store.held()
            });
            on(all - 1, |store, w, _| {
                edge(w, less);
                let mut gone = Vec::new();
                w.sweep(4_096, &mut |v| {
                    gone.push((v.key, v.age));
                    Freed::NOTHING
                });
                assert_eq!(gone, [(acct(0), age)]);
                assert_eq!(store.cutoff(), Some(age));
                assert_eq!(store.cutoff() < Some(CUTOFF_LEAST), age < CUTOFF_LEAST);
            });
        }
    }

    /// **The slot lane takes nothing from the allocator**: a head that
    /// moves two thousand buckets past what is filed grows no structure,
    /// and what the store holds does not rise, so that a store under its
    /// bound before a slot is under it after.
    #[test]
    fn the_slot_lane_takes_nothing_from_the_allocator() {
        let (store, _) = bounded(1 << 28, 4);
        let mut w = store.writer().unwrap();
        w.slot(&slot(1_000_000));
        for n in 0..100u32 {
            w.put(
                write(acct(n), 1_000_000, &[1; 100]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
        let (structure, holds) = (w.structure_bytes(), store.held());
        for step in 1..=2_000u64 {
            w.slot(&slot(1_000_000 + 64 * step));
            assert!(
                w.structure_bytes() <= structure && store.held() <= holds,
                "slot {step}: {} over {structure}",
                w.structure_bytes()
            );
        }
    }

    /// **The limit too small, both ways.** A store that must forget what
    /// was written in the last hundred slots reads a cutoff under
    /// [`CUTOFF_LEAST`]; once it forgets nothing for 150 slots more, the
    /// cutoff it says is past it. One that forgets only what is old says a
    /// cutoff past it at once.
    #[test]
    fn the_limit_too_small_is_said_both_ways() {
        let (store, _) = bounded(200_000, 4);
        let mut w = store.writer().unwrap();
        assert_eq!(store.cutoff(), None, "never forgot");
        w.slot(&slot(1_000_000));
        for n in 0..200u32 {
            let at = 999_900 + u64::from(n) / 2;
            w.put(
                write(acct(n), at, &vec![1; 4_000]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
        w.sweep(4_096, &mut |_| Freed::NOTHING);
        let cutoff = store.cutoff().unwrap();
        assert!(cutoff < CUTOFF_LEAST, "{cutoff}");
        w.slot(&slot(1_000_150));
        assert!(store.cutoff().unwrap() >= CUTOFF_LEAST);

        let (store, _) = bounded(200_000, 4);
        let mut w = store.writer().unwrap();
        w.slot(&slot(1_000_000));
        for n in 0..200u32 {
            let at = if n < 100 { 999_000 } else { 999_990 };
            w.put(
                write(acct(n), at, &vec![1; 1_000]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
        w.sweep(4_096, &mut |_| Freed::NOTHING);
        assert!(store.cutoff().unwrap() >= CUTOFF_LEAST);
        assert!(held(&store, acct(150)));
    }

    /// **A sweep lets go of 4,096 rows a step at most**: ten thousand
    /// accounts alone over the bound go over three steps, the oldest first.
    #[test]
    fn a_sweep_lets_go_of_its_rows_a_step_at_most() {
        let (store, _) = bounded(1, 4);
        let mut w = store.writer().unwrap();
        w.slot(&slot(1_000_000));
        for n in 0..10_000u32 {
            w.put(
                write(acct(n), 900_000 + u64::from(n), &[1; 64]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
        let mut steps = Vec::new();
        let mut last = 0;
        for _ in 0..3 {
            let swept = w.sweep(4_096, &mut |v| {
                assert!(v.age <= 1_000_000 - 900_000);
                last = v.age;
                Freed::NOTHING
            });
            steps.push(swept.rows);
        }
        assert_eq!(steps, [4_096, 4_096, 10_000 - 8_192]);
        assert!(last < 1_000_000 - 900_000 - 9_900);
    }

    /// **What is forgotten is not held, never stale**: a pool's accounts,
    /// once its unit went, read as not held; a write for its vault, which
    /// no venue claims, is not admitted; one for the pool's own account,
    /// which its venue claims, is a new row.
    #[test]
    fn what_is_forgotten_is_not_held_never_stale() {
        let (store, _) = bounded(1, 4);
        let mut w = store.writer().unwrap();
        w.slot(&slot(10_000));
        let (pool, vault) = (acct(1), acct(2));
        w.want(pool, UnitId(3), Class::Own);
        w.want(vault, UnitId(3), Class::Own);
        w.put(
            write(pool, 9_000, &[1; 300]),
            Some(Role::Pool),
            Origin::Feed,
        );
        w.put(write(vault, 9_000, &[2; 165]), None, Origin::Feed);
        let swept = w.sweep(4_096, &mut |_| Freed::NOTHING);
        assert_eq!((swept.evicted, swept.rows), (1, 2));
        assert_eq!(
            (store.get(&pool), store.get(&vault)),
            (Got::NotHeld, Got::NotHeld)
        );
        assert!(!store.partial(&vault));
        assert!(store.keys().is_empty());
        assert_eq!(
            w.put(write(vault, 9_500, &[3; 165]), None, Origin::Feed),
            Put::Unwanted
        );
        assert_eq!(store.get(&vault), Got::NotHeld);
        assert!(matches!(
            w.put(
                write(pool, 9_500, &[4; 300]),
                Some(Role::Pool),
                Origin::Feed
            ),
            Put::New(_)
        ));
    }

    /// Pool 1 (its account and its vault) last written at 50,000; twenty
    /// accounts alone written after it, at 60,000 to 61,216; the head at
    /// 100,000.
    fn written_long_ago(w: &mut Writer<'_>) {
        w.slot(&slot(100_000));
        let (pool, vault) = (acct(100), acct(101));
        w.want(pool, UnitId(1), Class::Own);
        w.want(vault, UnitId(1), Class::Own);
        w.put(
            write(pool, 50_000, &[1; 600]),
            Some(Role::Pool),
            Origin::Feed,
        );
        w.put(write(vault, 50_000, &[2; 165]), None, Origin::Feed);
        for n in 0..20 {
            let at = 60_000 + 64 * u64::from(n);
            w.put(
                write(acct(n), at, &[3; 4_000]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
    }

    /// **An admission does not forget what it writes**: a write at the
    /// head to the vault of a pool last written long ago, which needs
    /// room, forgets the oldest accounts alone written since, and neither
    /// the pool nor its vault: the vault is written, the pool held (red:
    /// the pool forgotten first, the write then dropped as no longer
    /// wanted).
    #[test]
    fn an_admission_forgets_neither_the_account_it_writes_nor_its_pool() {
        let all = on(1 << 28, |store, w, _| {
            written_long_ago(w);
            store.held()
        });
        on(all + 2_000, |store, w, ledger| {
            written_long_ago(w);
            assert!(store.held() <= bound(ledger));
            let mut gone = Vec::new();
            let put = w.put_room(
                write(acct(101), 100_000, &[4; 8_000]),
                None,
                Origin::Feed,
                &mut |v| {
                    gone.push(v);
                    Freed::NOTHING
                },
            );
            assert!(matches!(put, Put::Replaced(_)), "{put:?}");
            assert!(matches!(store.get(&acct(101)), Got::Present(_, 100_000, _)));
            assert!(held(store, acct(100)), "the pool is held");
            assert!(
                !gone.is_empty() && gone.iter().all(|v| v.unit == UnitId::NONE),
                "{gone:?}"
            );
            let kept = (0..20).filter(|n| held(store, acct(*n))).count();
            assert_eq!(kept, 20 - gone.len(), "the oldest went");
            assert!(gone
                .iter()
                .enumerate()
                .all(|(i, v)| v.key == acct(i as u32)));
            assert!(store.held() <= bound(ledger));
        });
    }

    /// splitmix64.
    struct Draw(u64);

    impl Draw {
        fn below(&mut self, n: u64) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            (z ^ (z >> 31)) % n.max(1)
        }
    }

    /// **After every admission the store is under its bound**: a walk of
    /// thirty thousand calls on a store of one shard (so that every run
    /// is the same), mostly puts with room made first, of 0 to 20,000
    /// bytes, new and over accounts held, beside wants of three classes,
    /// quotes stamping units, and sweeps: whatever a put admitted, what
    /// the store holds is under its bound after it, and the rows' part is
    /// a recount of the structures after every call (red: what filing
    /// takes not counted in an admission, or a write over an account held
    /// let in without room).
    #[test]
    fn after_every_admission_the_store_is_under_its_bound() {
        for (seed, state) in [(1u64, 300_000u64), (2, 600_000), (3, 1_000_000)] {
            on(state, |store, w, ledger| {
                let mut d = Draw(seed);
                let mut head = 1_000_000u64;
                w.slot(&slot(head));
                let (mut admitted, mut over) = (0, Vec::new());
                for step in 0..30_000u32 {
                    let roll = d.below(1_000);
                    if roll < 60 {
                        head += 1 + d.below(80);
                        w.slot(&slot(head));
                    } else if roll < 120 {
                        let class = [Class::Own, Class::Own, Class::Far][d.below(3) as usize];
                        w.want(
                            acct(d.below(3_000) as u32),
                            UnitId(d.below(200) as u32),
                            class,
                        );
                    } else if roll < 150 {
                        store.used(UnitId(d.below(200) as u32));
                    } else if roll < 170 {
                        w.sweep(1 + d.below(64) as u32, &mut |_| Freed::NOTHING);
                    } else {
                        let len = match d.below(10) {
                            0 => 0,
                            1 => 20_000,
                            _ => d.below(1_200) as usize,
                        };
                        let mut put = write(
                            acct(d.below(3_000) as u32),
                            head - d.below(400),
                            &vec![5; len],
                        );
                        if d.below(30) == 0 {
                            put.lamports = 0;
                        }
                        let role = (d.below(3) != 0).then_some(Role::Pool);
                        let put = w.put_room(put, role, Origin::Feed, &mut |_| Freed::NOTHING);
                        if put.changed() {
                            admitted += 1;
                            if store.held() > bound(ledger) {
                                over.push((step, store.held() - bound(ledger)));
                            }
                        }
                    }
                    let rows = ledger.report().parts[0].bytes;
                    assert_eq!(rows, w.structure_bytes(), "seed {seed} step {step}");
                }
                assert!(admitted > 10_000, "{admitted}");
                assert!(over.is_empty(), "seed {seed}: over after {over:?}");
            });
        }
    }

    /// **A store over its bound before an admission is under it after**,
    /// though the write adds nothing: wants and a put with no room made
    /// take a store of one shard over its bound, then a write that shrinks
    /// an account held is put with room made first (red: it found room for
    /// what it adds, nothing, and left the store over).
    #[test]
    fn a_store_over_its_bound_is_under_it_after_an_admission_that_adds_nothing() {
        let (store, ledger) = bounded(200_000, 1);
        let mut w = store.writer().unwrap();
        w.slot(&slot(1_000_000));
        for n in 0..40u32 {
            let at = 999_000 + u64::from(n);
            w.put_room(
                write(acct(n), at, &[1; 4_000]),
                Some(Role::Pool),
                Origin::Feed,
                &mut |_| Freed::NOTHING,
            );
        }
        assert!(store.held() <= bound(&ledger));
        for n in 100..130u32 {
            w.want(acct(n), UnitId(n), Class::Own);
        }
        w.put(
            write(acct(200), 999_999, &[2; 30_000]),
            Some(Role::Pool),
            Origin::Feed,
        );
        assert!(store.held() > bound(&ledger), "over before the admission");
        let mut gone = 0;
        let put = w.put_room(
            write(acct(39), 1_000_000, &[3; 3_536]),
            Some(Role::Pool),
            Origin::Feed,
            &mut |_| {
                gone += 1;
                Freed::NOTHING
            },
        );
        assert!(matches!(put, Put::Replaced(_)), "{put:?}");
        assert!(gone > 0);
        assert!(
            store.held() <= bound(&ledger),
            "{} over {}",
            store.held(),
            bound(&ledger)
        );
    }

    /// **A budget under one write refuses it**, counted, and the ledger
    /// names the part, which readiness reads; an account held is written
    /// all the same, never left stale.
    #[test]
    fn a_budget_under_one_write_refuses_it_and_the_ledger_names_the_part() {
        let (store, ledger) = bounded(40_000, 1);
        let mut w = store.writer().unwrap();
        w.slot(&slot(10_000));
        let mut forgot = 0;
        let small = w.put_room(
            write(acct(1), 9_000, &[1; 100]),
            Some(Role::Pool),
            Origin::Feed,
            &mut |_| {
                forgot += 1;
                Freed::NOTHING
            },
        );
        assert!(matches!(small, Put::New(_)));
        assert_eq!(ledger.report().refusing().count(), 0);
        let big = w.put_room(
            write(acct(2), 9_500, &vec![2; 64 << 10]),
            Some(Role::Pool),
            Origin::Feed,
            &mut |_| {
                forgot += 1;
                Freed::NOTHING
            },
        );
        assert_eq!(big, Put::Unwanted);
        assert_eq!(store.get(&acct(2)), Got::NotHeld);
        assert_eq!(store.counts().refused, 1);
        assert_eq!(
            ledger.report().refusing().collect::<Vec<_>>(),
            ["store.rows"]
        );
        assert_eq!(forgot, 1, "the small account went first, for nothing");
        let held_again = w.put_room(
            write(acct(3), 9_600, &[3; 100]),
            Some(Role::Pool),
            Origin::Feed,
            &mut |_| Freed::NOTHING,
        );
        let at = held_again.row().unwrap();
        let over = w.put_room(
            write(acct(3), 9_700, &vec![4; 64 << 10]),
            Some(Role::Pool),
            Origin::Feed,
            &mut |_| Freed::NOTHING,
        );
        assert!(
            over.changed(),
            "an account held is never left stale: {over:?}"
        );
        assert!(matches!(store.get(&acct(3)), Got::Present(_, 9_700, _)));
        assert_eq!(store.counts().refused, 1);
        let _ = at;
    }

    /// A store of a mebibyte full of accounts of 4,000 bytes written a
    /// bucket apart up to 3,025,600, the head there, the store swept after
    /// each; then the head `moved` on with nothing written. The head.
    fn full_to_the_head(w: &mut Writer<'_>, moved: u64) -> u64 {
        let mut at = 3_000_000;
        for m in 0..400u32 {
            at += 64;
            w.slot(&slot(at));
            feed(w, acct(m), at, 4_000, Some(Role::Pool), &mut Vec::new());
        }
        if moved > 0 {
            at += moved;
            w.slot(&slot(at));
        }
        at
    }

    /// **After an admission the store is under its bound, whatever the
    /// write's age**: a full store admits an account written at the head,
    /// an hour behind it, a day behind it (older than everything it keeps
    /// by 3,000 buckets) and ten days behind it (past the window), put by
    /// the feed, by a read and from a snapshot, with the head where the
    /// last write was and once it moved ten buckets on; and the bytes of an
    /// account a pool asked for, coming a day late, then the next account,
    /// or coming 250 to 470 buckets late, then an account older still, the
    /// unit filed again as old as its bytes on the way (in a store of one
    /// shard, which weighs the same at every run). Each is put, and the
    /// store is under its bound after (red: a day behind, 51,000 bytes
    /// over, or a third of a mebibyte once the head moved on: what the
    /// buckets kept take to reach the write said short; then, 8,728 bytes
    /// over: the write's room worked out before the unit was filed again,
    /// which grew the ring to a room the write grew past).
    #[test]
    fn after_an_admission_the_store_is_under_its_bound_whatever_the_writes_age() {
        let mut over = Vec::new();
        for back in [0u64, 9_000, 216_000, 2_160_000] {
            for origin in [Origin::Feed, Origin::Read, Origin::Snapshot] {
                for moved in [0, 640] {
                    let (store, ledger) = bounded(1 << 20, 4);
                    let mut w = store.writer().unwrap();
                    let head = full_to_the_head(&mut w, moved);
                    let put = w.put_room(
                        write(acct(77_777), head - back, &[5; 4_000]),
                        Some(Role::Pool),
                        origin,
                        &mut |_| Freed::NOTHING,
                    );
                    assert!(
                        matches!(put, Put::New(_)),
                        "{back} {origin:?} {moved}: {put:?}"
                    );
                    if store.held() > bound(&ledger) {
                        over.push((back, origin, moved, store.held() - bound(&ledger)));
                    }
                }
            }
        }
        for (late, then) in [
            (216_000, 0),
            (25_536, 41_152),
            (16_000, 40_000),
            (30_000, 60_000),
        ] {
            let (store, ledger) = bounded(1 << 20, 1);
            let mut w = store.writer().unwrap();
            let head = full_to_the_head(&mut w, 0);
            w.want(acct(88_888), UnitId(9), Class::Own);
            for (key, at, role) in [
                (acct(88_888), head - late, None),
                (acct(88_889), head - then, Some(Role::Pool)),
            ] {
                let put = w.put_room(write(key, at, &[6; 4_000]), role, Origin::Feed, &mut |_| {
                    Freed::NOTHING
                });
                assert!(matches!(put, Put::New(_)), "{put:?}");
                if store.held() > bound(&ledger) {
                    over.push((head - at, Origin::Feed, late, store.held() - bound(&ledger)));
                }
            }
        }
        assert!(
            over.is_empty(),
            "over its bound after an admission: {over:?}"
        );
    }

    /// The bucket's first slot of the oldest account `full_to_the_head`
    /// wrote that the store still holds.
    fn oldest_held(store: &Store) -> u64 {
        let m = (0..400u32).find(|m| held(store, acct(*m))).unwrap();
        3_000_000 + 64 * (u64::from(m) + 1)
    }

    /// **What forgetting files on the way is made room for too**: the
    /// write's room is worked out again on what the forgetting leaves. A
    /// full store of one shard: unit 1 owns an account written a bucket
    /// before the oldest it keeps and shares one with unit 2, written 150
    /// buckets before; then a new account written 300 buckets before is
    /// put with room made first. Forgetting unit 1 hands the shared
    /// account to unit 2, filed at its bucket, which grows the ring to
    /// room for 512; the write needs 538. The store is under its bound
    /// after, unit 1 gone (red: 12,720 bytes over, the write's room worked
    /// out before unit 2 was filed, the ring grown from 512 to 1,024 where
    /// it was said to grow to 538).
    #[test]
    fn what_forgetting_files_on_the_way_is_made_room_for() {
        let (store, ledger) = bounded(1 << 20, 1);
        let mut w = store.writer().unwrap();
        let head = full_to_the_head(&mut w, 0);
        let (own, shared) = (acct(90_001), acct(90_002));
        w.want(own, UnitId(1), Class::Own);
        w.want(shared, UnitId(1), Class::Own);
        w.want(shared, UnitId(2), Class::Own);
        let none = &mut |_| Freed::NOTHING;
        let at = oldest_held(&store) - 64 * 150;
        w.put_room(write(shared, at, &[3; 165]), None, Origin::Feed, none);
        let mut n = 0;
        while bound(&ledger).saturating_sub(store.held()) > 6_000 {
            n += 1;
            let w4 = write(acct(80_000 + n), head, &[4; 4_000]);
            w.put_room(w4, Some(Role::Pool), Origin::Feed, none);
        }
        let first = oldest_held(&store);
        w.put_room(
            write(own, first - 64, &[2; 4_000]),
            None,
            Origin::Feed,
            none,
        );
        let put = w.put_room(
            write(acct(77_777), first - 64 * 300, &[5; 4_000]),
            Some(Role::Pool),
            Origin::Feed,
            none,
        );
        assert!(matches!(put, Put::New(_)), "{put:?}");
        assert!(!held(&store, own), "unit 1 went");
        assert!(
            store.held() <= bound(&ledger),
            "{} over {}",
            store.held() - bound(&ledger),
            bound(&ledger)
        );
    }

    /// **A unit quoted since and filed again by the forgetting is made
    /// room for too**: a full store of one shard; unit 5 owns an account
    /// written a bucket before the oldest kept; the head moves 30 buckets
    /// on with nothing written; 256 units that own nothing are quoted, so
    /// that the list of units stamped is full, then unit 5 is, its stamp
    /// not listed; then a new account written 300 buckets before the
    /// oldest is put with room made first. The forgetting reaches unit 5,
    /// finds it used since, and files it again at the head, which grows the
    /// ring to room for 512; the write needs 569. The store is under its
    /// bound after, unit 5 held (red: 11,440 bytes over, the write's room
    /// worked out before unit 5 was filed again).
    #[test]
    fn a_unit_quoted_since_and_filed_on_the_way_is_made_room_for() {
        let (store, ledger) = bounded(1 << 20, 1);
        let mut w = store.writer().unwrap();
        let mut head = full_to_the_head(&mut w, 0);
        let pool = acct(90_005);
        w.want(pool, UnitId(5), Class::Own);
        let none = &mut |_| Freed::NOTHING;
        let first = oldest_held(&store);
        w.put_room(
            write(pool, first - 64, &[2; 4_000]),
            None,
            Origin::Feed,
            none,
        );
        let quoted = 10..10 + crate::STAMPED as u32;
        for u in quoted.clone() {
            w.want(dad_token::address::CLOCK_SYSVAR, UnitId(u), Class::Own);
        }
        head += 30 * 64;
        w.slot(&slot(head));
        for u in quoted {
            assert!(store.used(UnitId(u)));
        }
        assert!(store.used(UnitId(5)), "stamped, not listed");
        let first = oldest_held(&store).min(first - 64);
        let put = w.put_room(
            write(acct(77_777), first - 64 * 300, &[5; 4_000]),
            Some(Role::Pool),
            Origin::Feed,
            none,
        );
        assert!(matches!(put, Put::New(_)), "{put:?}");
        assert!(held(&store, pool), "used since: kept");
        assert!(
            store.held() <= bound(&ledger),
            "{} over {}",
            store.held() - bound(&ledger),
            bound(&ledger)
        );
    }

    /// **An admission's cutoff is read over what it may forget**, the
    /// account it writes and that account's unit not counted: unit 7 holds
    /// forty accounts written 100 buckets back, the oldest; a hundred
    /// accounts alone are written at the head, the store under 90 % of its
    /// bound; then one of unit 7's accounts grows by 480,000 bytes, with
    /// room made first. What is over 90 % is less than unit 7 alone, so a
    /// cutoff read with it is unit 7's age, and nothing but unit 7 is that
    /// old. Accounts alone at the head go, unit 7 stays, and the store is
    /// under its bound after (red: 35,928 bytes over and nothing forgotten,
    /// the same cutoff read again with unit 7 in it).
    #[test]
    fn an_admissions_cutoff_is_read_over_what_it_may_forget() {
        let (store, ledger) = bounded(1 << 20, 1);
        let mut w = store.writer().unwrap();
        let head = 3_000_000;
        w.slot(&slot(head));
        for k in 0..40u32 {
            w.want(acct(70_000 + k), UnitId(7), Class::Own);
            w.put(
                write(acct(70_000 + k), head - 6_400, &[2; 4_000]),
                None,
                Origin::Feed,
            );
        }
        for k in 0..100u32 {
            w.put(
                write(acct(k), head, &[3; 4_000]),
                Some(Role::Pool),
                Origin::Feed,
            );
        }
        assert!(store.held() * 100 < bound(&ledger) * 90);
        let mut gone = Vec::new();
        let put = w.put_room(
            write(acct(70_000), head - 6_400, &vec![9; 480_000]),
            None,
            Origin::Feed,
            &mut |v| {
                gone.push(v);
                Freed::NOTHING
            },
        );
        assert!(matches!(put, Put::Replaced(_)), "{put:?}");
        assert!(
            (0..40).all(|k| held(&store, acct(70_000 + k))),
            "unit 7 stays"
        );
        assert!(!gone.is_empty() && gone.iter().all(|v| v.unit == UnitId::NONE && v.age == 0));
        assert!(
            store.held() <= bound(&ledger),
            "{} over {}",
            store.held() - bound(&ledger),
            bound(&ledger)
        );
    }

    /// A store of `shards` shards on a ledger of the parts a router
    /// declares of the store, its rows, their bytes, its fixed parts and
    /// the balances that wait, whose state tier may hold `state` bytes.
    fn as_a_router(state: u64, shards: u32) -> (Store, Arc<Ledger>) {
        let limit = Limit::from_bytes(GIB).unwrap();
        let mut parts = crate::PARTS.to_vec();
        parts.push(BALANCES);
        let fixed: u64 = (parts.iter())
            .filter_map(|p| match p.bound {
                Bound::Bytes(bytes) => Some(bytes),
                _ => None,
            })
            .sum();
        parts.push(PartSpec {
            name: "test.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(limit.budget() - fixed - state),
        });
        let ledger = Arc::new(Ledger::new(Some(limit), &parts).unwrap().0);
        (Store::new(ledger.clone(), &[OWNER], shards), ledger)
    }

    /// **The least state tier admits every new pool, whatever its age**: a
    /// store of the router's 1,024 shards, its ledger made as a router
    /// makes it, its state tier the least a router starts with, is given
    /// 6,000 new pools a slot apart, each its account of 1,544 bytes and two
    /// vaults of 165, put with room made first and wanted by the pool's
    /// unit, a sweep after each, as the writer's loop does; then a new
    /// pool's account written 100 to 32,000 buckets behind the head, and one
    /// past the window; then, the head moved 20,000 buckets on at once, 200
    /// new pools a bucket apart. None is refused, and the store is under its
    /// bound after each admission. It holds while the units table, which
    /// never shrinks, fits beside the ring of ages at its most: 6,000 unit
    /// numbers here (red: the shards' first chunks counted among the rows
    /// filled the tier, 17,909 accounts refused; and at a least of a
    /// mebibyte, the ring of ages could not reach a write 10,000 buckets
    /// back, nor a head 20,000 on).
    #[test]
    fn the_least_state_tier_admits_every_new_pool() {
        let (store, ledger) = as_a_router(crate::STATE_LEAST, crate::RowId::SHARDS);
        let mut w = store.writer().unwrap();
        let (mut refused, mut over) = (Vec::new(), Vec::new());
        let none = &mut |_| Freed::NOTHING;
        let mut put = |w: &mut Writer<'_>, key: Address, at: u64, len: usize, unit: u32| {
            let put = w.put_room(
                write(key, at, &vec![1; len]),
                Some(Role::Pool),
                Origin::Feed,
                none,
            );
            if !put.changed() {
                refused.push((unit, at, put));
            }
            if store.held() > bound(&ledger) {
                over.push((unit, store.held() - bound(&ledger)));
            }
            w.want(key, UnitId(unit), Class::Own);
        };
        let mut head = 300_000_000;
        for n in 0..6_000u32 {
            head += 1;
            w.slot(&slot(head));
            put(&mut w, acct(3 * n), head, 1_544, n);
            put(&mut w, acct(3 * n + 1), head, 165, n);
            put(&mut w, acct(3 * n + 2), head, 165, n);
            w.sweep(4_096, &mut |_| Freed::NOTHING);
        }
        let far = [100u64, 1_000, 4_000, 10_000, 16_000, 32_000, 40_000];
        for (n, back) in (6_000u32..).zip(far) {
            put(&mut w, acct(3 * n), head - 64 * back, 1_544, n);
            w.sweep(4_096, &mut |_| Freed::NOTHING);
        }
        head += 64 * 20_000;
        for n in 7_000..7_200u32 {
            head += 64;
            w.slot(&slot(head));
            put(&mut w, acct(3 * n), head, 1_544, n);
            w.sweep(4_096, &mut |_| Freed::NOTHING);
        }
        assert!(
            refused.is_empty() && store.counts().refused == 0,
            "{} refused, the first {:?}",
            refused.len(),
            refused.first()
        );
        assert_eq!(ledger.report().refusing().count(), 0);
        assert!(over.is_empty(), "over its bound after {over:?}");
    }

    /// **The shards' first structures are a fixed part, to the byte**: a
    /// store of the router's 1,024 shards on a ledger that declares
    /// [`SHARDS`](crate::SHARDS) counts them there at its bound, a shard an
    /// entry, before any row; one of 16 shards, what it made; and as
    /// accounts come, are written over and are forgotten, the rows' part
    /// stays what the store's other structures hold, the fixed part where
    /// it was (red: first chunks made with the shards' first rows and
    /// counted among them).
    #[test]
    fn the_shards_first_structures_are_a_fixed_part_to_the_byte() {
        let fixed = |ledger: &Ledger| {
            let part = ledger.report();
            let part = part.part("store.shards").unwrap();
            (part.entries, part.bytes)
        };
        // A mebibyte, so that 6,000 writes over 4,000 accounts forget.
        let (store, ledger) = as_a_router(1 << 20, crate::RowId::SHARDS);
        let bound = ledger.bound(ledger.part("store.shards").unwrap());
        assert_eq!(fixed(&ledger), (1_024, bound));
        let (store16, ledger16) = as_a_router(1 << 20, 16);
        assert_eq!(fixed(&ledger16), (16, bound / 64));
        drop(store16);
        let mut w = store.writer().unwrap();
        let none = &mut |_| Freed::NOTHING;
        for n in 0..6_000u32 {
            let at = 1_000_000 + u64::from(n / 4);
            w.slot(&slot(at));
            let key = acct(n % 4_000);
            w.put_room(
                write(key, at, &vec![1; 300]),
                Some(Role::Pool),
                Origin::Feed,
                none,
            );
            let rows = ledger.report().part("store.rows").unwrap().bytes;
            assert_eq!(rows, w.structure_bytes(), "account {n}");
            assert_eq!(fixed(&ledger), (1_024, bound), "account {n}");
        }
        assert!(ledger.report().part("store.rows").unwrap().evicted > 0);
    }
}
