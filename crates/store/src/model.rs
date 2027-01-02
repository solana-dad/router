//! **The store as a map**: every rule of the store, written as plainly as
//! it can be, with no care for time or memory.
//!
//! It is the body of [`Store`](crate::Store) today, behind one lock, and
//! the oracle every later store is held to: on the same calls, a store
//! answers what this answers. What it does:
//!
//! - rows by key in a sorted map, each numbered by a [`RowId`] whose
//!   shard is read from the key's first two bytes and whose place is the
//!   first free one of the shard;
//! - [`Model::put`] in the order the [`crate`] states, a write past
//!   the head by more than [`AHEAD`] stamped with the head, a write of no
//!   lamports an absence, no snapshot's record into a sysvar's row;
//!   [`Model::put_balance`] into wanted rows only, the others waiting in
//!   a list until a row is first wanted, [`WAIT_SLOTS`] behind the head
//!   at most;
//! - the units that want a row, its class, and what may be forgotten:
//!   a unit is as fresh as the latest slot of its own accounts that are
//!   not far arrays, an account alone or a far array as its own; each is
//!   filed in the 64-slot bucket of that slot (a row awaiting its bytes:
//!   the head's when it was wanted), and its age is the head's
//!   bucket less that, a far array's [`FAR_AGES`] times over; what a
//!   follower holds of a unit beside its rows ([`Model::state`]) is filed
//!   with the unit, [`STATE_AGES`] times over; the sysvars it holds from
//!   the start are no unit's and never go. Over the bound a cutoff is read
//!   over every row (for an admission, every row it may forget), the age
//!   at which what is that old or older frees the excess down to 90 %;
//!   then, the oldest first, anything that old may go: which of the oldest
//!   is the store's choice, which the model is handed ([`Model::sweep`]).
//!   What is held is weighed with each place let go as room;
//! - each row's place weighs [`PLACE`] bytes and each account its
//!   allocation ([`data_bytes`]); the bytes of a store's own structures,
//!   which a map does not have, it may be told ([`Model::structure`]);
//! - the head, the coverage a gap moves, the clock and the rent from the
//!   sysvars held.
//!
//! What it leaves to the store that replaces it: the journal of slots and
//! a dead slot's writes, the watched inputs other than the two sysvars,
//! the freshness a quote gives a pool, and the snapshot.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use dad_budget::{Ledger, PartId};
use dad_source::{AccountWrite, BalanceWrite, Gap, SlotSeen, SlotStatus, WriteOrder};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_token::rent::{self, NoRate};
use dad_venue::{Account, Address, Clock, Role};

use crate::api::{
    Class, Coverage, Evicted, Freed, Got, Origin, Put, RowId, SlotVerdict, Swept, UnitId, AHEAD,
    BALANCES, CLOCK_BEHIND, DATA, FAR_AGES, ROWS, STATE_AGES, WAITING, WAIT_SLOTS,
};
use crate::fresh::UNITS;
use crate::histogram::{bucket_of, FAR, OWN, STATE, WINDOW};
use crate::parts::{data_bytes, PLACE};
use crate::sweep::{excess, has_room};

/// The length of a token account, which a balance's image is.
const TOKEN_ACCOUNT_LEN: usize = 165;
/// Where a token account's amount is.
const AMOUNT: std::ops::Range<usize> = 64..72;
/// Where a token account's state is: 1, initialized.
const STATE_AT: usize = 108;
/// What a balance that waits is counted at.
const WAITED: u64 = size_of::<BalanceWrite>() as u64;

/// What a row holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Bytes {
    /// Wanted, not written yet.
    Awaiting,
    /// Not on chain at the row's slot.
    Absent,
    Present(Account),
}

#[derive(Debug, Clone)]
struct Row {
    at: RowId,
    bytes: Bytes,
    slot: u64,
    order: WriteOrder,
    origin: Origin,
    /// The place of the last balance put into it, `(slot, tx_index)`.
    balance: Option<(u64, u32)>,
    /// An image a balance made: not the account's whole bytes.
    partial: bool,
    /// Never forgotten: the sysvars.
    pinned: bool,
    /// A unit asked for it.
    wanted: bool,
    /// The units that want it, and what it is to the first.
    tenants: BTreeSet<UnitId>,
    class: Class,
}

impl Row {
    fn data_len(&self) -> u64 {
        match &self.bytes {
            Bytes::Present(account) => data_bytes(account.data.len()),
            _ => 0,
        }
    }

    /// The unit whose own account it is, where one unit alone wants it.
    fn own_unit(&self) -> Option<UnitId> {
        match (self.tenants.len(), self.tenants.first()) {
            (1, Some(&unit)) => Some(unit),
            _ => None,
        }
    }
}

/// **The store as a map.** See the [module](self).
pub struct Model {
    ledger: Arc<Ledger>,
    rows_part: Option<PartId>,
    data_part: Option<PartId>,
    balances_part: Option<PartId>,
    shards: u32,
    rows: BTreeMap<Address, Row>,
    /// Per shard, its places: the key each holds, and the free ones.
    places: Vec<Vec<Option<Address>>>,
    free: Vec<BTreeSet<u32>>,
    head: Option<u64>,
    coverage: Coverage,
    /// The balances for accounts not wanted, in the order they came.
    waiting: VecDeque<BalanceWrite>,
    counts: Counts,
    /// Each unit's last quote: its bucket, plus one.
    used: BTreeMap<UnitId, u64>,
    /// What the follower holds of each unit beside its rows.
    states: BTreeMap<UnitId, u64>,
    /// What the rows' part is charged for the store's structures.
    structure: u64,
    /// Places let go and not given again, in every shard.
    let_go: u64,
    /// The cutoff while it forgets down to 90 %.
    episode: Option<u64>,
    /// The places of the transactions told.
    told: crate::order::Places,
}

/// **What may be forgotten**, as the model works it out over every row:
/// its class, its bucket, what forgetting it frees, and how it is handed
/// on.
#[derive(Debug, Clone, Copy)]
struct Target {
    class: usize,
    bucket: u64,
    bytes: u64,
    evicted: Evicted,
}

/// What the model counted: what the store counts.
pub use crate::api::Counts;

impl Model {
    /// See [`Store::new`](crate::Store::new).
    pub fn new(ledger: Arc<Ledger>, _owners: &[Address], shards: u32) -> Model {
        let shards = shards.clamp(1, RowId::SHARDS);
        let mut model = Model {
            rows_part: ledger.part(ROWS.name),
            data_part: ledger.part(DATA.name),
            balances_part: ledger.part(BALANCES.name),
            ledger,
            shards,
            rows: BTreeMap::new(),
            places: vec![Vec::new(); shards as usize],
            free: vec![BTreeSet::new(); shards as usize],
            head: None,
            coverage: Coverage::default(),
            waiting: VecDeque::new(),
            counts: Counts::default(),
            used: BTreeMap::new(),
            states: BTreeMap::new(),
            structure: 0,
            let_go: 0,
            episode: None,
            told: crate::order::Places::default(),
        };
        for sysvar in [CLOCK_SYSVAR, RENT_SYSVAR] {
            if let Some(row) = model.make(sysvar) {
                row.pinned = true;
                row.wanted = true;
            }
        }
        model
    }

    /// What it counted.
    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    /// A new row for `key`, awaiting bytes, charged; `None` where its
    /// shard has no place left, counted.
    fn make(&mut self, key: Address) -> Option<&mut Row> {
        let bytes: &[u8] = key.as_ref();
        let shard = u32::from(u16::from_le_bytes([bytes[0], bytes[1]])) % self.shards;
        let s = shard as usize;
        let place = match self.free[s].pop_first() {
            Some(place) => place,
            None => self.places[s].len() as u32,
        };
        let Some(at) = RowId::new(shard, place) else {
            self.counts.refused += 1;
            if let Some(part) = self.rows_part {
                self.ledger.refused(part);
            }
            return None;
        };
        if place as usize == self.places[s].len() {
            self.places[s].push(Some(key));
        } else {
            self.places[s][place as usize] = Some(key);
        }
        // A place let go is given again; else one more place.
        let grown = if self.let_go > 0 {
            self.let_go -= 1;
            0
        } else {
            PLACE
        };
        self.structure += grown;
        if let Some(part) = self.rows_part {
            self.ledger.charge(part, 1, grown);
        }
        let row = Row {
            at,
            bytes: Bytes::Awaiting,
            // Awaiting its bytes, as fresh as the head that wanted it.
            slot: self.head.unwrap_or(0),
            order: WriteOrder::UNKNOWN,
            origin: Origin::Feed,
            balance: None,
            partial: false,
            pinned: false,
            wanted: false,
            tenants: BTreeSet::new(),
            class: Class::Own,
        };
        Some(self.rows.entry(key).or_insert(row))
    }

    /// Lets the row of `key` go; its bytes and row credited, as evicted
    /// where `evicted`. The bytes it freed.
    fn remove(&mut self, key: &Address, evicted: bool) -> u64 {
        let Some(row) = self.rows.remove(key) else {
            return 0;
        };
        let (s, place) = (row.at.shard() as usize, row.at.place());
        self.places[s][place as usize] = None;
        self.free[s].insert(place);
        let data = row.data_len();
        self.let_go += 1;
        for (part, entries, bytes) in [
            (self.rows_part, 1, 0),
            (self.data_part, u32::from(data > 0), data),
        ] {
            match part {
                Some(part) if evicted => self.ledger.evicted(part, entries, bytes),
                Some(part) => self.ledger.credit(part, entries, bytes),
                None => {}
            }
        }
        PLACE + data
    }

    /// **The store's structures weigh `bytes`, and `free` places wait to
    /// be given again**: what a store's allocator holds and a map does not,
    /// told to the model so that both weigh the same.
    pub fn structure(&mut self, bytes: u64, free: u64) {
        if let Some(part) = self.rows_part {
            if bytes > self.structure {
                self.ledger.charge(part, 0, bytes - self.structure);
            } else {
                self.ledger.credit(part, 0, self.structure - bytes);
            }
        }
        self.structure = bytes;
        self.let_go = free;
    }

    /// **What it holds**, a place let go among it: see
    /// [`Store::held`](crate::Store::held).
    pub fn held(&self) -> u64 {
        self.ledger.state_bytes()
    }

    /// Puts `bytes` into the row of `key`, the ledger told of the change.
    fn fill(&mut self, key: &Address, bytes: Bytes, slot: u64, order: WriteOrder, origin: Origin) {
        let Some(row) = self.rows.get_mut(key) else {
            return;
        };
        let was = row.data_len();
        row.bytes = bytes;
        row.slot = slot;
        row.order = order;
        row.origin = origin;
        row.balance = None;
        row.partial = false;
        let now = row.data_len();
        if let Some(part) = self.data_part {
            self.ledger.credit(part, u32::from(was > 0), was);
            self.ledger.charge(part, u32::from(now > 0), now);
        }
    }

    /// A slot as the store takes it: one too far past the head is the
    /// head's.
    fn stamp(&mut self, slot: u64) -> u64 {
        match self.head {
            Some(head) if slot > head.saturating_add(AHEAD) => {
                self.counts.stamped += 1;
                head
            }
            _ => slot,
        }
    }

    /// **Whether a write of `origin` at `slot` and `order` replaces what
    /// `row` holds.** The order of the [crate](crate), for a row that
    /// holds an account or an absence.
    fn replaces(
        &mut self,
        row: &Row,
        slot: u64,
        order: WriteOrder,
        origin: Origin,
        place: Option<u32>,
    ) -> bool {
        match origin {
            // A record replaces only an earlier record of a lower slot:
            // an account a save took twice loads at its fresher copy.
            Origin::Snapshot => row.origin == Origin::Snapshot && slot > row.slot,
            // A balance put as a write has no place in its slot: as a
            // read, it replaces only at a higher slot.
            // A read is the whole account: it replaces an image a balance
            // made at the image's own slot.
            Origin::Read => slot > row.slot || (row.partial && slot == row.slot),
            Origin::Balance => slot > row.slot,
            Origin::Feed if slot != row.slot => slot > row.slot,
            // Both placed in the slot: the later place replaces, and at
            // the same one the write.
            Origin::Feed if place.is_some() && row.balance.is_some() => {
                place.zip(row.balance).is_some_and(|(p, (_, at))| p >= at)
            }
            Origin::Feed => {
                let ordered = match row.origin {
                    Origin::Feed => order.within_session(row.order),
                    _ => None,
                };
                match ordered {
                    Some(o) => o.is_gt(),
                    None => {
                        self.counts.ties += 1;
                        true
                    }
                }
            }
        }
    }

    /// See [`Writer::put`](crate::Writer::put).
    pub fn put(&mut self, w: AccountWrite, role: Option<Role>, o: Origin) -> Put {
        let admit = role.is_some() || crate::admit::feed_mint(&w, o);
        let slot = self.stamp(w.slot);
        let order = if o == Origin::Feed {
            w.order
        } else {
            WriteOrder::UNKNOWN
        };
        let place = if o == Origin::Feed {
            self.told.of(w.cause, w.slot)
        } else {
            None
        };
        let bytes = if w.lamports == 0 {
            Bytes::Absent
        } else {
            Bytes::Present(Account {
                data: w.data,
                owner: w.owner,
                lamports: w.lamports,
            })
        };
        let at = match self.rows.get(&w.key) {
            Some(row) => row.at,
            None if !admit => {
                *self.counts.dropped.entry(w.owner).or_insert(0) += 1;
                return Put::Unwanted;
            }
            None => match self.make(w.key) {
                Some(row) => row.at,
                None => return Put::Unwanted,
            },
        };
        let Some(row) = self.rows.get(&w.key).cloned() else {
            return Put::Unwanted;
        };
        // A sysvar is read from the chain, never from a file.
        if o == Origin::Snapshot && row.pinned {
            self.counts.older += 1;
            return Put::Older(at);
        }
        // Placed as its transaction, its place where the stream's order
        // was: as the store keeps it in one field.
        let placed = |m: &mut Model| {
            if let (Some(p), Some(r)) = (place, m.rows.get_mut(&w.key)) {
                r.balance = Some((slot, p));
                r.order = WriteOrder(u64::from(p));
            }
        };
        if row.bytes == Bytes::Awaiting {
            self.fill(&w.key, bytes, slot, order, o);
            placed(self);
            return Put::New(at);
        }
        if self.replaces(&row, slot, order, o, place) {
            self.fill(&w.key, bytes, slot, order, o);
            placed(self);
            Put::Replaced(at)
        } else {
            self.counts.older += 1;
            Put::Older(at)
        }
    }

    /// See [`Writer::place`](crate::Writer::place).
    pub fn place(&mut self, cause: [u8; 8], slot: u64, index: u32) {
        self.told.tell(cause, slot, index);
    }

    /// See [`Writer::put_balance`](crate::Writer::put_balance).
    pub fn put_balance(&mut self, b: &BalanceWrite) -> Put {
        let row = match self.rows.get(&b.account) {
            Some(row) if row.wanted => row.clone(),
            _ => {
                self.wait(b);
                return Put::Unwanted;
            }
        };
        let slot = self.stamp(b.slot);
        let image = || {
            let mut data = vec![0u8; TOKEN_ACCOUNT_LEN];
            data[..32].copy_from_slice(b.mint.as_ref());
            data[32..64].copy_from_slice(b.wallet.as_ref());
            data[AMOUNT].copy_from_slice(&b.amount.to_le_bytes());
            data[STATE_AT] = 1;
            Account {
                data: data.into(),
                owner: b.token_program,
                lamports: 0,
            }
        };
        let put = match &row.bytes {
            Bytes::Awaiting | Bytes::Absent => {
                if row.bytes == Bytes::Absent && slot <= row.slot {
                    self.counts.older += 1;
                    return Put::Older(row.at);
                }
                if b.before == Some(b.amount) {
                    return Put::Unwanted;
                }
                let made = Bytes::Present(image());
                let put = if row.bytes == Bytes::Awaiting {
                    Put::New(row.at)
                } else {
                    Put::Replaced(row.at)
                };
                self.fill(&b.account, made, slot, WriteOrder::UNKNOWN, Origin::Balance);
                if let Some(r) = self.rows.get_mut(&b.account) {
                    r.partial = true;
                }
                put
            }
            Bytes::Present(account) => {
                if account.data.len() < AMOUNT.end {
                    return Put::Unwanted;
                }
                let older = match row.balance {
                    Some(place) => place >= (slot, b.tx_index),
                    None => row.slot >= slot,
                };
                if older {
                    self.counts.older += 1;
                    return Put::Older(row.at);
                }
                let mut data = account.data.to_vec();
                data[AMOUNT].copy_from_slice(&b.amount.to_le_bytes());
                let patched = Bytes::Present(Account {
                    data: data.into(),
                    ..account.clone()
                });
                self.fill(
                    &b.account,
                    patched,
                    slot,
                    WriteOrder::UNKNOWN,
                    Origin::Balance,
                );
                if let Some(r) = self.rows.get_mut(&b.account) {
                    r.partial = row.partial;
                }
                Put::Replaced(row.at)
            }
        };
        if let Some(r) = self.rows.get_mut(&b.account) {
            r.balance = Some((slot, b.tx_index));
        }
        put
    }

    /// A balance for an account not wanted waits, the oldest going when
    /// [`WAITING`] wait.
    fn wait(&mut self, b: &BalanceWrite) {
        if self.waiting.len() == WAITING {
            self.waiting.pop_front();
            self.counts.waited_out += 1;
            if let Some(part) = self.balances_part {
                self.ledger.evicted(part, 1, WAITED);
            }
        }
        self.waiting.push_back(*b);
        if let Some(part) = self.balances_part {
            self.ledger.charge(part, 1, WAITED);
        }
    }

    /// **The balances that waited for `key`**, now wanted: those no more
    /// than [`WAIT_SLOTS`] behind the head are put, in the order they came;
    /// none of them waits any more.
    fn waited(&mut self, key: &Address) {
        let head = self.head;
        let mut of_key = Vec::new();
        self.waiting.retain(|b| {
            let mine = b.account == *key;
            if mine {
                of_key.push(*b);
            }
            !mine
        });
        if let Some(part) = self.balances_part {
            self.ledger
                .credit(part, of_key.len() as u32, of_key.len() as u64 * WAITED);
        }
        for b in of_key {
            if head.is_none_or(|head| b.slot.saturating_add(WAIT_SLOTS) >= head) {
                self.put_balance(&b);
            }
        }
    }

    /// See [`Writer::absent`](crate::Writer::absent).
    pub fn absent(&mut self, key: &Address, slot: u64) {
        let Some(row) = self.rows.get(key).cloned() else {
            return;
        };
        let slot = self.stamp(slot);
        if row.bytes == Bytes::Awaiting
            || self.replaces(&row, slot, WriteOrder::UNKNOWN, Origin::Read, None)
        {
            self.fill(key, Bytes::Absent, slot, WriteOrder::UNKNOWN, Origin::Read);
        }
    }

    /// See [`Writer::want`](crate::Writer::want). A key its shard has no
    /// place for gets no row, and the refusal is counted: it is answered
    /// [`RowId::NONE`].
    pub fn want(&mut self, key: Address, unit: UnitId, class: Class) -> RowId {
        let at = match self.rows.get(&key) {
            Some(row) => row.at,
            None => match self.make(key) {
                Some(row) => row.at,
                None => return RowId::NONE,
            },
        };
        let first = match self.rows.get_mut(&key) {
            Some(row) => !std::mem::replace(&mut row.wanted, true),
            None => false,
        };
        self.join(at, unit, class);
        if first {
            self.waited(&key);
        }
        at
    }

    /// See [`Writer::unwant`](crate::Writer::unwant).
    pub fn unwant(&mut self, key: &Address) {
        self.let_go_alone(key, Bytes::Awaiting);
    }

    /// See [`Writer::forget_absences`](crate::Writer::forget_absences), of
    /// one key.
    pub fn forget_absence(&mut self, key: &Address) {
        self.let_go_alone(key, Bytes::Absent);
    }

    /// The row of `key`, in no unit and no sysvar's, let go where it holds
    /// `bytes`.
    fn let_go_alone(&mut self, key: &Address, bytes: Bytes) {
        let alone = |row: &Row| row.bytes == bytes && row.tenants.is_empty() && !row.pinned;
        if self.rows.get(key).is_some_and(alone) {
            self.remove(key, false);
        }
    }

    /// See [`Writer::join`](crate::Writer::join): the sysvars are no
    /// unit's, so that a write of one keeps no unit while room is made
    /// for it.
    pub fn join(&mut self, at: RowId, unit: UnitId, class: Class) {
        let Some(key) = self.key_at(at) else { return };
        let Some(row) = self.rows.get_mut(&key) else {
            return;
        };
        if unit == UnitId::NONE || unit.0 >= UNITS || row.pinned {
            return;
        }
        if row.tenants.is_empty() || row.tenants.contains(&unit) {
            row.class = class;
        }
        row.tenants.insert(unit);
        if row.tenants.len() > 1 {
            row.class = Class::Shared;
        }
    }

    /// See [`Writer::slot`](crate::Writer::slot).
    pub fn slot(&mut self, s: &SlotSeen) -> SlotVerdict {
        if s.status == SlotStatus::Dead {
            return SlotVerdict {
                head: self.head(),
                advanced: false,
                dead: true,
            };
        }
        let advanced = self.head.is_none_or(|head| s.slot > head);
        if advanced {
            self.head = Some(s.slot);
        }
        SlotVerdict {
            head: self.head(),
            advanced,
            dead: false,
        }
    }

    /// See [`Writer::gap`](crate::Writer::gap).
    pub fn gap(&mut self, g: &Gap) {
        let c = &mut self.coverage;
        c.covered_since = c.covered_since.max(g.resume);
        c.unread_below = c.covered_since;
    }

    /// See [`Writer::repaired`](crate::Writer::repaired).
    pub fn repaired(&mut self, to: u64) {
        let c = &mut self.coverage;
        c.reread_done_to = c.reread_done_to.max(to.min(c.covered_since));
    }

    /// See [`Writer::repaired_past`](crate::Writer::repaired_past).
    pub fn repaired_past(&mut self, end: u64) {
        let c = &mut self.coverage;
        if c.reread_done_to < end {
            c.unread_below = c.unread_below.min(end);
        }
    }

    fn key_at(&self, at: RowId) -> Option<Address> {
        if at == RowId::NONE {
            return None;
        }
        *self
            .places
            .get(at.shard() as usize)?
            .get(at.place() as usize)?
    }

    /// See [`Store::get`](crate::Store::get).
    pub fn get(&self, key: &Address) -> Got {
        match self.rows.get(key) {
            Some(row) => match &row.bytes {
                Bytes::Present(account) => Got::Present(account.clone(), row.slot, row.at),
                Bytes::Absent => Got::Absent(row.slot),
                Bytes::Awaiting => Got::NotHeld,
            },
            None => Got::NotHeld,
        }
    }

    /// See [`Store::get_at`](crate::Store::get_at).
    pub fn get_at(&self, at: RowId, key: &Address) -> Got {
        match self.key_at(at) {
            Some(held) if held == *key => self.get(key),
            _ => Got::NotHeld,
        }
    }

    /// See [`Store::partial`](crate::Store::partial).
    pub fn partial(&self, key: &Address) -> bool {
        self.rows.get(key).is_some_and(|row| row.partial)
    }

    /// See [`Store::keys`](crate::Store::keys).
    pub fn keys(&self) -> Vec<Address> {
        self.rows
            .iter()
            .filter(|(_, row)| row.bytes != Bytes::Awaiting)
            .map(|(key, _)| *key)
            .collect()
    }

    /// See [`Store::head`](crate::Store::head).
    pub fn head(&self) -> u64 {
        self.head.unwrap_or(0)
    }

    /// See [`Store::clock`](crate::Store::clock): the sysvar's slot at 0,
    /// its epoch at 16 and its time at 32.
    pub fn clock(&self) -> Option<Clock> {
        let Got::Present(account, ..) = self.get(&CLOCK_SYSVAR) else {
            return None;
        };
        let word = |at: usize| -> Option<[u8; 8]> { account.data.get(at..at + 8)?.try_into().ok() };
        let clock = Clock {
            slot: u64::from_le_bytes(word(0)?),
            epoch: u64::from_le_bytes(word(16)?),
            unix_timestamp: i64::from_le_bytes(word(32)?),
        };
        (self.head().saturating_sub(clock.slot) <= CLOCK_BEHIND).then_some(clock)
    }

    /// See [`Store::rent`](crate::Store::rent).
    pub fn rent(&self) -> Result<u64, NoRate> {
        match self.get(&RENT_SYSVAR) {
            Got::Present(account, ..) => rent::rate(&account.data),
            _ => Err(NoRate::NotTheSysvar),
        }
    }

    /// See [`Store::coverage`](crate::Store::coverage).
    pub fn coverage(&self) -> Coverage {
        self.coverage
    }

    /// Whether what it holds is under 90 % of the state tier's bound: what
    /// a sweep stops at.
    pub fn has_room(&self) -> bool {
        self.bound()
            .is_none_or(|bound| has_room(self.held(), bound))
    }

    fn bound(&self) -> Option<u64> {
        let bound = self.ledger.bound(self.rows_part?);
        (bound != u64::MAX).then_some(bound)
    }

    /// **Everything it may forget**, worked out over every row: each unit
    /// with an own account that is not a far array, as fresh as the latest
    /// of those, named by the first by address; each far array; each
    /// account alone that holds something. Not the sysvars.
    fn targets(&self) -> Vec<Target> {
        let head = self.head();
        let mut units: BTreeMap<UnitId, (u64, u64, Address)> = BTreeMap::new();
        let mut targets = Vec::new();
        for (key, row) in &self.rows {
            if row.pinned {
                continue;
            }
            let bytes = PLACE + row.data_len();
            match (row.own_unit(), row.class) {
                (Some(unit), Class::Far) => targets.push(Target {
                    class: FAR,
                    bucket: bucket_of(row.slot),
                    bytes,
                    evicted: Evicted {
                        unit,
                        key: *key,
                        class: Class::Far,
                        age: head.saturating_sub(row.slot).saturating_mul(FAR_AGES),
                    },
                }),
                (Some(unit), _) => {
                    let u = units.entry(unit).or_insert((0, 0, *key));
                    u.0 = u.0.max(row.slot);
                    u.1 += bytes;
                }
                (None, _) if row.tenants.is_empty() && row.bytes != Bytes::Awaiting => targets
                    .push(Target {
                        class: OWN,
                        bucket: bucket_of(row.slot),
                        bytes,
                        evicted: Evicted {
                            unit: UnitId::NONE,
                            key: *key,
                            class: Class::Own,
                            age: head.saturating_sub(row.slot),
                        },
                    }),
                (None, _) => {}
            }
        }
        for (unit, (slot, bytes, key)) in units {
            // As fresh as its latest own write, or its last quote.
            let (bucket, slot) = match self.used.get(&unit) {
                Some(&used) if used - 1 > bucket_of(slot) => (used - 1, (used - 1) * 64),
                _ => (bucket_of(slot), slot),
            };
            targets.push(Target {
                class: OWN,
                bucket,
                bytes,
                evicted: Evicted {
                    unit,
                    key,
                    class: Class::Own,
                    age: head.saturating_sub(slot),
                },
            });
            // Its state, as fresh as it is.
            if let Some(&state) = self.states.get(&unit) {
                targets.push(Target {
                    class: STATE,
                    bucket,
                    bytes: state,
                    evicted: Evicted {
                        unit,
                        key,
                        class: Class::State,
                        age: head.saturating_sub(slot).saturating_mul(STATE_AGES),
                    },
                });
            }
        }
        targets
    }

    /// See [`Writer::state`](crate::Writer::state): what the follower
    /// holds of `unit` beside its rows.
    pub fn state(&mut self, unit: UnitId, bytes: u64) {
        if unit == UnitId::NONE || unit.0 >= UNITS {
            return;
        }
        if bytes == 0 {
            self.states.remove(&unit);
        } else {
            self.states.insert(unit, bytes);
        }
    }

    /// See [`Store::used`](crate::Store::used): the unit stamped with the
    /// head's bucket, where its stamp is of an earlier one.
    pub fn used(&mut self, unit: UnitId) -> bool {
        let Some(head) = self.head else {
            return false;
        };
        let now = bucket_of(head).min(u64::from(u32::MAX - 1)) + 1;
        let stamp = self.used.entry(unit).or_insert(0);
        if *stamp >= now {
            return false;
        }
        *stamp = now;
        true
    }

    /// **A put with room made first**: see
    /// [`Writer::put_room`](crate::Writer::put_room). What the store asked
    /// room for, a round of forgetting each (`asked`: what the write adds,
    /// worked out again on what each round left, and the key it keeps where
    /// it had one), and what it weighed at each step (`trace`: its
    /// structures' bytes and free places) are the store's own, which a map
    /// does not have; what is forgotten, in what order, and whether a new
    /// account is refused (a round forgot nothing, and it did not fit), the
    /// model works out.
    #[allow(clippy::too_many_arguments)]
    pub fn put_room(
        &mut self,
        w: AccountWrite,
        role: Option<Role>,
        o: Origin,
        asked: &[(u64, Option<Address>)],
        trace: &[(u64, u64)],
        choose: &mut dyn FnMut(&[Evicted]) -> Option<usize>,
        on_evict: &mut dyn FnMut(Evicted) -> Freed,
    ) -> Put {
        if asked.is_empty() || self.bound().is_none() {
            return self.put(w, role, o);
        }
        let mut steps = trace.iter();
        let mut stopped = None;
        for &(cost, keep) in asked {
            let swept = self.forget_for(u32::MAX, cost, true, keep, &mut steps, choose, on_evict);
            if swept.evicted == 0 {
                stopped = Some(keep);
                break;
            }
        }
        if stopped == Some(None) {
            self.counts.refused += 1;
            if let Some(part) = self.rows_part {
                self.ledger.refused(part);
            }
            return Put::Unwanted;
        }
        self.put(w, role, o)
    }

    /// The age of `t` in buckets, times its class's: [`WINDOW`] buckets
    /// or more behind the head's is the age of everything older.
    fn age(&self, t: &Target) -> u64 {
        let age = bucket_of(self.head()).saturating_sub(t.bucket).min(WINDOW);
        match t.class {
            FAR => age * FAR_AGES,
            STATE => age * STATE_AGES,
            _ => age,
        }
    }

    /// **What it may forget, by age**: per class and bucket (`None`: the
    /// one of everything older), the bytes forgetting it frees, as a store
    /// files them.
    pub fn ages(&self) -> Vec<(usize, Option<u64>, u64)> {
        let mut by: BTreeMap<(usize, u64), u64> = BTreeMap::new();
        let head = bucket_of(self.head());
        for t in self.targets() {
            let at = if head.saturating_sub(t.bucket) >= WINDOW {
                0
            } else {
                t.bucket + 1
            };
            *by.entry((t.class, at)).or_default() += t.bytes;
        }
        by.into_iter()
            .map(|((class, at), bytes)| (class, at.checked_sub(1), bytes))
            .collect()
    }

    /// **The cutoff** that frees `excess`: walking from the oldest, the
    /// age at which what is that old or older first frees it; 0 where
    /// everything does not. What an admission of `keep` passes over is not
    /// counted.
    fn cutoff(&self, excess: u64, keep: Option<Address>) -> u64 {
        let mut by_age: BTreeMap<u64, u64> = BTreeMap::new();
        for t in self.targets() {
            if self.passed_over(&t, keep) {
                continue;
            }
            *by_age.entry(self.age(&t)).or_default() += t.bytes;
        }
        let mut freed = 0u64;
        for (age, bytes) in by_age.into_iter().rev() {
            freed = freed.saturating_add(bytes);
            if freed >= excess {
                return age;
            }
        }
        0
    }

    /// **Lets a victim go**: a far array or an account alone, or a unit's
    /// own accounts, the unit leaving every row it shares. The rows and
    /// the bytes it freed.
    fn evict(&mut self, victim: &Evicted) -> (u32, u64) {
        if victim.class == Class::State {
            self.states.remove(&victim.unit);
            return (0, 0);
        }
        let gone: Vec<Address> = if victim.class == Class::Far || victim.unit == UnitId::NONE {
            vec![victim.key]
        } else {
            for row in self.rows.values_mut() {
                if row.tenants.len() > 1
                    && row.tenants.remove(&victim.unit)
                    && row.tenants.len() == 1
                {
                    row.class = Class::Own;
                }
            }
            self.rows
                .iter()
                .filter(|(_, row)| row.own_unit() == Some(victim.unit) && !row.pinned)
                .map(|(key, _)| *key)
                .collect()
        };
        let mut bytes = 0;
        for key in &gone {
            bytes += self.remove(key, true);
        }
        if victim.class != Class::Far && victim.unit != UnitId::NONE {
            self.used.remove(&victim.unit);
            self.states.remove(&victim.unit);
        }
        (gone.len() as u32, bytes)
    }

    /// Whether `t` is the account an admission writes, `keep`, or the unit
    /// whose own that account is: not forgotten to make room for it.
    fn passed_over(&self, t: &Target, keep: Option<Address>) -> bool {
        if t.evicted.unit == UnitId::NONE || t.evicted.class == Class::Far {
            Some(t.evicted.key) == keep
        } else {
            let kept = keep.and_then(|k| self.rows.get(&k)).and_then(Row::own_unit);
            Some(t.evicted.unit) == kept
        }
    }

    /// **Whether anything is left that an admission of `keep` may
    /// forget**: an admission forgets until it fits, or until nothing is.
    pub fn may_forget(&self, keep: &Address) -> bool {
        self.targets()
            .iter()
            .any(|t| !self.passed_over(t, Some(*keep)))
    }

    /// **A sweep**: see [`Writer::sweep`](crate::Writer::sweep). Of the
    /// oldest that may go, `choose` names the one that goes (`None`: stop
    /// here); then it is handed to `on_evict`, and let go. What the store
    /// weighed at each step is taken from its `trace`, where it has one.
    pub fn sweep(
        &mut self,
        rows: u32,
        trace: &[(u64, u64)],
        choose: &mut dyn FnMut(&[Evicted]) -> Option<usize>,
        on_evict: &mut dyn FnMut(Evicted) -> Freed,
    ) -> Swept {
        self.forget_for(rows, 0, false, None, &mut trace.iter(), choose, on_evict)
    }

    /// **Forgets, oldest first**: down to 90 % with `cost` more held, at
    /// most `rows` rows; or, for an admission, until `cost` more fits, the
    /// account at `keep` and its unit passed over, what the store weighed at
    /// each step taken from its `steps`.
    #[allow(clippy::too_many_arguments)]
    pub fn forget_for(
        &mut self,
        rows: u32,
        cost: u64,
        admission: bool,
        keep: Option<Address>,
        steps: &mut std::slice::Iter<'_, (u64, u64)>,
        choose: &mut dyn FnMut(&[Evicted]) -> Option<usize>,
        on_evict: &mut dyn FnMut(Evicted) -> Freed,
    ) -> Swept {
        let mut swept = Swept::default();
        let mut work = 0u32;
        let Some(bound) = self.bound() else {
            return swept;
        };
        let weigh = |m: &mut Model, steps: &mut std::slice::Iter<'_, (u64, u64)>| {
            if let Some(&(bytes, free)) = steps.next() {
                m.structure(bytes, free);
            }
            m.held()
        };
        if self.episode.is_none() {
            let held = weigh(self, steps).saturating_add(cost);
            if held <= bound {
                return swept;
            }
            self.episode = Some(self.cutoff(excess(held, bound), keep));
        }
        loop {
            let held = weigh(self, steps).saturating_add(cost);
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
            let may: Vec<(u64, Evicted)> = self
                .targets()
                .iter()
                .filter(|t| !self.passed_over(t, keep))
                .map(|t| (self.age(t), t.evicted))
                .filter(|(age, _)| *age >= a)
                .collect();
            let Some(oldest) = may.iter().map(|(age, _)| *age).max() else {
                let again = self.cutoff(excess(held, bound), keep);
                if again >= a {
                    // The store weighed once more: its shards gave back what
                    // no row needed, which a map does not hold.
                    if !steps.as_slice().is_empty() {
                        continue;
                    }
                    break;
                }
                self.episode = Some(again);
                continue;
            };
            let first: Vec<Evicted> = may
                .into_iter()
                .filter(|(age, _)| *age == oldest)
                .map(|(_, v)| v)
                .collect();
            let Some(victim) = choose(&first).and_then(|i| first.get(i).copied()) else {
                break;
            };
            swept.freed += on_evict(victim).bytes;
            let (gone, bytes) = self.evict(&victim);
            swept.rows += gone;
            work = work.saturating_add(gone.max(1));
            swept.bytes += bytes;
            swept.evicted += 1;
        }
        swept
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_budget::{Bound, Limit, PartSpec, Tier, GIB};
    use dad_source::Gap;

    use crate::{Store, BALANCES, PARTS};

    const KEY: Address = Address::new_from_array([7; 32]);
    const OWNER: Address = Address::new_from_array([0xEE; 32]);
    const MINT: Address = Address::new_from_array([0xA1; 32]);
    const WALLET: Address = Address::new_from_array([0xB2; 32]);

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn model() -> Model {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        Model::new(Arc::new(ledger), &[], 4)
    }

    /// A token account's worth of `byte`, written at `slot` in `order`.
    fn write(key: Address, slot: u64, order: WriteOrder, byte: u8) -> AccountWrite {
        AccountWrite {
            key,
            owner: OWNER,
            lamports: 1,
            data: vec![byte; TOKEN_ACCOUNT_LEN].into(),
            slot,
            order,
            cause: None,
        }
    }

    fn balance(slot: u64, tx_index: u32, amount: u64) -> BalanceWrite {
        BalanceWrite {
            account: KEY,
            mint: MINT,
            wallet: WALLET,
            token_program: OWNER,
            amount,
            before: Some(amount + 1),
            slot,
            tx_index,
        }
    }

    /// One thing the store is told.
    #[derive(Debug, Clone, Copy)]
    enum Step {
        /// A write of the feed: slot, session (0: no order), place, byte.
        Feed(u64, u16, u64, u8),
        /// A read from the node: slot, byte.
        Read(u64, u8),
        /// A snapshot's record: slot, byte.
        Snapshot(u64, u8),
        /// A balance: slot, place in the slot, amount.
        Balance(u64, u32, u64),
        /// A read that found the account not on chain: slot.
        Absent(u64),
        /// A write put with [`Origin::Balance`]: slot, byte.
        Put(u64, u8),
    }

    fn apply(m: &mut Model, step: Step) -> Put {
        let order = |session, place| WriteOrder::new(session, place).unwrap_or(WriteOrder::UNKNOWN);
        match step {
            Step::Feed(slot, session, place, byte) => m.put(
                write(KEY, slot, order(session, place), byte),
                None,
                Origin::Feed,
            ),
            Step::Read(slot, byte) => m.put(
                write(KEY, slot, WriteOrder::UNKNOWN, byte),
                None,
                Origin::Read,
            ),
            Step::Snapshot(slot, byte) => m.put(
                write(KEY, slot, WriteOrder::UNKNOWN, byte),
                None,
                Origin::Snapshot,
            ),
            Step::Balance(slot, tx_index, amount) => {
                m.put_balance(&balance(slot, tx_index, amount))
            }
            Step::Absent(slot) => m.put(
                AccountWrite {
                    lamports: 0,
                    data: Vec::new().into(),
                    ..write(KEY, slot, WriteOrder::UNKNOWN, 0)
                },
                None,
                Origin::Read,
            ),
            Step::Put(slot, byte) => m.put(
                write(KEY, slot, WriteOrder::UNKNOWN, byte),
                None,
                Origin::Balance,
            ),
        }
    }

    /// What the row holds at the end.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Holds {
        /// The bytes of a write of this byte.
        Write(u8),
        /// A balance of this amount.
        Balance(u64),
        /// The account's absence.
        Absent,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Did {
        New,
        Replaced,
        Older,
    }

    /// **The proof of the order**: the table of the crate's rules, each
    /// row a wanted account told two or three things, what the last did,
    /// and what the row holds after.
    #[test]
    fn the_model_puts_in_the_order_of_the_table() {
        use Step::{Absent as A, Balance as B, Feed as F, Put as P, Read as R, Snapshot as S};
        let table: &[(&str, &[Step], Did, u64, Holds)] = &[
            (
                "a higher slot replaces",
                &[F(10, 1, 5, 1), F(11, 1, 1, 2)],
                Did::Replaced,
                11,
                Holds::Write(2),
            ),
            (
                "a lower slot is refused",
                &[F(10, 1, 5, 1), F(9, 1, 9, 2)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "one session: a later write replaces",
                &[F(10, 1, 5, 1), F(10, 1, 6, 2)],
                Did::Replaced,
                10,
                Holds::Write(2),
            ),
            (
                "one session: an earlier write is refused",
                &[F(10, 1, 5, 1), F(10, 1, 4, 2)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "one session: the same place is refused",
                &[F(10, 1, 5, 1), F(10, 1, 5, 2)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "two sessions at one slot: the last replaces",
                &[F(10, 1, 5, 1), F(10, 2, 1, 2)],
                Did::Replaced,
                10,
                Holds::Write(2),
            ),
            (
                "no order at one slot: the last replaces",
                &[F(10, 0, 0, 1), F(10, 0, 0, 2)],
                Did::Replaced,
                10,
                Holds::Write(2),
            ),
            (
                "one ordered, one not: the last replaces",
                &[F(10, 1, 5, 1), F(10, 0, 0, 2)],
                Did::Replaced,
                10,
                Holds::Write(2),
            ),
            (
                "a read at an equal slot is refused",
                &[F(10, 1, 5, 1), R(10, 2)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "a read at a higher slot replaces",
                &[F(10, 1, 5, 1), R(11, 2)],
                Did::Replaced,
                11,
                Holds::Write(2),
            ),
            (
                "a read at a lower slot is refused",
                &[F(10, 1, 5, 1), R(9, 2)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "a read over a read at one slot is refused",
                &[R(10, 1), R(10, 2)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "a write over a read at one slot replaces",
                &[R(10, 1), F(10, 1, 1, 2)],
                Did::Replaced,
                10,
                Holds::Write(2),
            ),
            (
                "a snapshot's record never replaces what the chain wrote",
                &[F(10, 1, 5, 1), S(11, 2)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "a snapshot's record never replaces a read",
                &[R(5, 1), S(6, 2)],
                Did::Older,
                5,
                Holds::Write(1),
            ),
            (
                "a snapshot's record replaces a record of a lower slot",
                &[S(5, 1), S(6, 2)],
                Did::Replaced,
                6,
                Holds::Write(2),
            ),
            (
                "a snapshot's record never replaces a record of its slot",
                &[S(6, 1), S(6, 2)],
                Did::Older,
                6,
                Holds::Write(1),
            ),
            (
                "a snapshot's record fills a row awaiting bytes",
                &[S(5, 2)],
                Did::New,
                5,
                Holds::Write(2),
            ),
            (
                "a write over a snapshot's record at one slot replaces",
                &[S(5, 1), F(5, 1, 1, 2)],
                Did::Replaced,
                5,
                Holds::Write(2),
            ),
            (
                "a balance never replaces bytes of its slot",
                &[F(10, 1, 5, 1), B(10, 3, 77)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "a balance never replaces bytes of a higher slot",
                &[F(11, 1, 5, 1), B(10, 9, 77)],
                Did::Older,
                11,
                Holds::Write(1),
            ),
            (
                "a balance replaces bytes of a lower slot",
                &[F(10, 1, 5, 1), B(11, 3, 77)],
                Did::Replaced,
                11,
                Holds::Balance(77),
            ),
            (
                "a balance of an earlier place is refused",
                &[F(10, 1, 5, 1), B(11, 3, 77), B(11, 2, 88)],
                Did::Older,
                11,
                Holds::Balance(77),
            ),
            (
                "a balance of a later place replaces",
                &[F(10, 1, 5, 1), B(11, 3, 77), B(11, 4, 88)],
                Did::Replaced,
                11,
                Holds::Balance(88),
            ),
            (
                "a balance of a later slot replaces",
                &[F(10, 1, 5, 1), B(11, 3, 77), B(12, 0, 88)],
                Did::Replaced,
                12,
                Holds::Balance(88),
            ),
            (
                "a write at a balance's slot replaces it",
                &[F(10, 1, 5, 1), B(11, 3, 77), F(11, 1, 6, 2)],
                Did::Replaced,
                11,
                Holds::Write(2),
            ),
            (
                "a balance after a write of its slot is refused",
                &[F(10, 1, 5, 1), B(11, 3, 77), F(11, 1, 6, 2), B(11, 5, 88)],
                Did::Older,
                11,
                Holds::Write(2),
            ),
            (
                "a read at a balance's slot is refused",
                &[F(10, 1, 5, 1), B(11, 3, 77), R(11, 2)],
                Did::Older,
                11,
                Holds::Balance(77),
            ),
            (
                "a balance of the same place is refused",
                &[F(10, 1, 5, 1), B(11, 3, 77), B(11, 3, 88)],
                Did::Older,
                11,
                Holds::Balance(77),
            ),
            (
                "a balance at an absence's slot is refused",
                &[F(10, 1, 5, 1), A(11), B(11, 3, 77)],
                Did::Older,
                11,
                Holds::Absent,
            ),
            (
                "a balance after an absence's slot makes an image",
                &[F(10, 1, 5, 1), A(11), B(12, 3, 77)],
                Did::Replaced,
                12,
                Holds::Balance(77),
            ),
            (
                "a read at an image's slot replaces it",
                &[B(9, 2, 77), R(9, 2)],
                Did::Replaced,
                9,
                Holds::Write(2),
            ),
            (
                "an absence read at an image's slot replaces it",
                &[B(9, 2, 77), A(9)],
                Did::Replaced,
                9,
                Holds::Absent,
            ),
            (
                "a read below an image's slot is refused",
                &[B(9, 2, 77), R(8, 2)],
                Did::Older,
                9,
                Holds::Balance(77),
            ),
            (
                "a write at an image's slot replaces it",
                &[B(9, 2, 77), F(9, 1, 1, 2)],
                Did::Replaced,
                9,
                Holds::Write(2),
            ),
            (
                "a balance put as a write never replaces bytes of its slot",
                &[F(10, 1, 5, 1), P(10, 2)],
                Did::Older,
                10,
                Holds::Write(1),
            ),
            (
                "a balance put as a write replaces bytes of a lower slot",
                &[F(10, 1, 5, 1), P(11, 2)],
                Did::Replaced,
                11,
                Holds::Write(2),
            ),
        ];
        for (name, steps, did, slot, holds) in table {
            let mut m = model();
            m.want(KEY, UnitId(1), Class::Own);
            let mut last = Put::Unwanted;
            for step in *steps {
                last = apply(&mut m, *step);
            }
            let got = match last {
                Put::New(_) => Did::New,
                Put::Replaced(_) => Did::Replaced,
                Put::Older(_) => Did::Older,
                Put::Unwanted => panic!("{name}: not admitted"),
            };
            assert_eq!(got, *did, "{name}");
            if *holds == Holds::Absent {
                assert_eq!(m.get(&KEY), Got::Absent(*slot), "{name}");
                continue;
            }
            let Got::Present(account, held_slot, _) = m.get(&KEY) else {
                panic!("{name}: not held");
            };
            let amount = u64::from_le_bytes(account.data[AMOUNT].try_into().unwrap());
            let held = match holds {
                Holds::Write(byte) => {
                    (account.data[0], amount) == (*byte, u64::from_le_bytes([*byte; 8]))
                }
                Holds::Balance(want) => amount == *want,
                Holds::Absent => false,
            };
            assert!(held, "{name}: holds {:?}, amount {amount}", account.data[0]);
            assert_eq!(held_slot, *slot, "{name}");
        }
    }

    #[test]
    fn an_absence_is_held_at_its_slot_and_ordered_as_a_read() {
        let mut m = model();
        m.want(KEY, UnitId(1), Class::Own);
        m.absent(&KEY, 4);
        assert_eq!(m.get(&KEY), Got::Absent(4));
        m.put(write(KEY, 10, WriteOrder::UNKNOWN, 1), None, Origin::Feed);
        m.absent(&KEY, 10);
        assert!(matches!(m.get(&KEY), Got::Present(_, 10, _)));
        m.absent(&KEY, 11);
        assert_eq!(m.get(&KEY), Got::Absent(11));
        // A write of no lamports is the account closed at its slot.
        let closed = AccountWrite {
            lamports: 0,
            ..write(KEY, 12, WriteOrder::UNKNOWN, 0)
        };
        assert!(matches!(
            m.put(closed, None, Origin::Feed),
            Put::Replaced(_)
        ));
        assert_eq!(m.get(&KEY), Got::Absent(12));
        // A key with no row is not held as an absence.
        m.absent(&key(9), 50);
        assert_eq!(m.get(&key(9)), Got::NotHeld);
    }

    #[test]
    fn an_account_no_venue_claims_is_admitted_only_where_wanted() {
        let mut m = model();
        assert_eq!(
            m.put(write(key(1), 5, WriteOrder::UNKNOWN, 1), None, Origin::Feed),
            Put::Unwanted
        );
        assert_eq!(
            m.put(write(key(2), 5, WriteOrder::UNKNOWN, 1), None, Origin::Feed),
            Put::Unwanted
        );
        assert_eq!(m.counts().dropped.get(&OWNER), Some(&2));
        assert_eq!(m.get(&key(1)), Got::NotHeld);
        let put = m.put(
            write(key(1), 5, WriteOrder::UNKNOWN, 1),
            Some(Role::Pool),
            Origin::Feed,
        );
        assert!(matches!(put, Put::New(_)));
        let at = m.want(key(2), UnitId(3), Class::Own);
        assert_eq!(m.get(&key(2)), Got::NotHeld, "wanted, not read yet");
        assert_eq!(
            m.put(write(key(2), 6, WriteOrder::UNKNOWN, 1), None, Origin::Feed),
            Put::New(at)
        );
        assert!(matches!(m.get_at(at, &key(2)), Got::Present(_, 6, a) if a == at));
        assert_eq!(m.get_at(at, &key(1)), Got::NotHeld);
        assert_eq!(m.keys(), [key(1), key(2)]);
        // A balance for a row nobody wants is not put.
        let mut stray = balance(7, 0, 5);
        stray.account = key(1);
        assert_eq!(m.put_balance(&stray), Put::Unwanted);
    }

    #[test]
    fn a_balance_for_a_wanted_row_not_read_makes_a_partial_image_once_it_moved() {
        let mut m = model();
        m.want(KEY, UnitId(1), Class::Own);
        let unmoved = BalanceWrite {
            before: Some(5),
            ..balance(9, 2, 5)
        };
        assert_eq!(m.put_balance(&unmoved), Put::Unwanted);
        assert_eq!(m.get(&KEY), Got::NotHeld);
        assert!(matches!(m.put_balance(&balance(9, 2, 6)), Put::New(_)));
        let Got::Present(account, 9, _) = m.get(&KEY) else {
            panic!("an image");
        };
        assert_eq!(account.data.len(), TOKEN_ACCOUNT_LEN);
        assert_eq!(&account.data[..32], MINT.as_ref());
        assert_eq!(&account.data[32..64], WALLET.as_ref());
        assert_eq!(&account.data[AMOUNT], &6u64.to_le_bytes());
        assert_eq!(account.data[STATE_AT], 1);
        assert_eq!(account.owner, OWNER);
        assert!(m.rows[&KEY].partial);
        // The account's own bytes replace it.
        m.put(write(KEY, 10, WriteOrder::UNKNOWN, 3), None, Origin::Feed);
        assert!(!m.rows[&KEY].partial);
    }

    /// **A balance before its account is wanted waits**: a unit that
    /// wants the account within [`WAIT_SLOTS`] of the head takes it, in
    /// the order the balances came; one further behind is not put; past
    /// [`WAITING`] the oldest goes, counted.
    #[test]
    fn a_balance_not_wanted_waits_two_slots_for_its_row() {
        let (ledger, _) = Ledger::new(None, &[PARTS[0], PARTS[1], BALANCES]).unwrap();
        let ledger = Arc::new(ledger);
        let mut m = Model::new(ledger.clone(), &[], 4);
        let seen = |slot| SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        };
        m.slot(&seen(100));
        assert_eq!(m.put_balance(&balance(99, 3, 6)), Put::Unwanted);
        assert_eq!(m.put_balance(&balance(99, 4, 7)), Put::Unwanted);
        assert_eq!(m.get(&KEY), Got::NotHeld, "waits: no row");
        let waited = ledger.report().part("store.balances").unwrap().entries;
        assert_eq!(waited, 2);
        m.slot(&seen(101));
        m.want(KEY, UnitId(1), Class::Own);
        let Got::Present(account, 99, _) = m.get(&KEY) else {
            panic!("an image of the last balance");
        };
        assert_eq!(&account.data[AMOUNT], &7u64.to_le_bytes());
        assert!(m.rows[&KEY].partial);
        assert_eq!(ledger.report().part("store.balances").unwrap().entries, 0);
        // Wanted again: nothing waits for it any more.
        m.want(KEY, UnitId(2), Class::Own);
        assert!(matches!(m.get(&KEY), Got::Present(_, 99, _)));
        // Three slots behind when its row is wanted: not put.
        let mut late = balance(98, 0, 9);
        late.account = key(3);
        m.put_balance(&late);
        m.want(key(3), UnitId(1), Class::Own);
        assert_eq!(m.get(&key(3)), Got::NotHeld);
        // A row held but not wanted: the balance waits for the want.
        m.put(
            write(key(4), 90, WriteOrder::UNKNOWN, 1),
            Some(Role::Pool),
            Origin::Feed,
        );
        let mut held = balance(101, 0, 5);
        held.account = key(4);
        assert_eq!(m.put_balance(&held), Put::Unwanted);
        m.want(key(4), UnitId(1), Class::Own);
        let Got::Present(account, 101, _) = m.get(&key(4)) else {
            panic!("the balance put into the bytes held");
        };
        assert_eq!(&account.data[AMOUNT], &5u64.to_le_bytes());
        // Past the most that wait, the oldest goes.
        for n in 0..=WAITING as u64 {
            let mut b = balance(101, n as u32, n);
            b.account = key(5);
            m.put_balance(&b);
        }
        assert_eq!(m.counts().waited_out, 1);
        assert_eq!(
            ledger.report().part("store.balances").unwrap().entries,
            WAITING as u64
        );
    }

    /// **A sysvar is never read from a file**: a snapshot's record does not
    /// fill its row, which the chain's write then does.
    #[test]
    fn a_snapshots_record_never_fills_a_sysvar() {
        let mut m = model();
        let mut clock = vec![0u8; 40];
        clock[..8].copy_from_slice(&1_000u64.to_le_bytes());
        let record = AccountWrite {
            key: CLOCK_SYSVAR,
            owner: OWNER,
            lamports: 1,
            data: clock.into(),
            slot: 1_000,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        assert!(matches!(
            m.put(record.clone(), None, Origin::Snapshot),
            Put::Older(_)
        ));
        assert_eq!((m.get(&CLOCK_SYSVAR), m.clock()), (Got::NotHeld, None));
        assert_eq!(m.counts().older, 1);
        assert!(matches!(m.put(record, None, Origin::Feed), Put::New(_)));
        assert_eq!(m.clock().map(|c| c.slot), Some(1_000));
    }

    #[test]
    fn a_write_far_past_the_head_is_stamped_with_it() {
        let mut m = model();
        // No head yet: nothing to stamp against.
        m.want(key(1), UnitId(1), Class::Own);
        m.put(
            write(key(1), 1_000, WriteOrder::UNKNOWN, 1),
            None,
            Origin::Feed,
        );
        assert!(matches!(m.get(&key(1)), Got::Present(_, 1_000, _)));
        let seen = |slot| SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        };
        assert_eq!(
            m.slot(&seen(100)),
            SlotVerdict {
                head: 100,
                advanced: true,
                dead: false
            }
        );
        assert!(!m.slot(&seen(99)).advanced);
        let dead = SlotSeen {
            status: SlotStatus::Dead,
            ..seen(150)
        };
        assert!(m.slot(&dead).dead);
        assert_eq!(m.head(), 100);
        m.want(key(2), UnitId(1), Class::Own);
        m.put(
            write(key(2), 100 + AHEAD, WriteOrder::UNKNOWN, 1),
            None,
            Origin::Feed,
        );
        assert!(matches!(m.get(&key(2)), Got::Present(_, 164, _)));
        m.put(
            write(key(2), 101 + AHEAD, WriteOrder::UNKNOWN, 2),
            None,
            Origin::Feed,
        );
        assert!(
            matches!(m.get(&key(2)), Got::Present(_, 164, _)),
            "stamped 100: older"
        );
        assert_eq!(m.counts().stamped, 1);
    }

    #[test]
    fn the_clock_and_rent_are_read_from_the_sysvars_held() {
        let mut m = model();
        assert_eq!((m.clock(), m.rent()), (None, Err(NoRate::NotTheSysvar)));
        let mut clock = vec![0u8; 40];
        clock[..8].copy_from_slice(&1_000u64.to_le_bytes());
        clock[16..24].copy_from_slice(&900u64.to_le_bytes());
        clock[32..40].copy_from_slice(&1_700_000_000i64.to_le_bytes());
        let sysvar = |key, data: Vec<u8>| AccountWrite {
            key,
            owner: OWNER,
            lamports: 1,
            data: data.into(),
            slot: 1_000,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        m.put(sysvar(CLOCK_SYSVAR, clock), None, Origin::Feed);
        let mut rent = 3_480u64.to_le_bytes().to_vec();
        rent.extend_from_slice(&2.0f64.to_le_bytes());
        rent.push(50);
        m.put(sysvar(RENT_SYSVAR, rent), None, Origin::Feed);
        let want = Clock {
            slot: 1_000,
            unix_timestamp: 1_700_000_000,
            epoch: 900,
        };
        assert_eq!(m.clock(), Some(want));
        assert_eq!(m.rent(), Ok(6_960));
        let seen = |slot| SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        };
        m.slot(&seen(1_000 + CLOCK_BEHIND));
        assert_eq!(m.clock(), Some(want));
        m.slot(&seen(1_001 + CLOCK_BEHIND));
        assert_eq!(m.clock(), None, "257 slots behind");
    }

    #[test]
    fn a_gap_moves_coverage_forward_only() {
        let mut m = model();
        let gap = |last, resume| Gap {
            last,
            resume,
            cause: dad_source::GapCause::Detached,
        };
        m.gap(&gap(10, 20));
        assert_eq!(
            m.coverage(),
            Coverage {
                covered_since: 20,
                reread_done_to: 0,
                unread_below: 20,
            }
        );
        m.gap(&gap(3, 5));
        assert_eq!(m.coverage().covered_since, 20);
        m.repaired(30);
        assert_eq!(m.coverage().reread_done_to, 20, "never past the hole's end");
        m.repaired(10);
        assert_eq!(m.coverage().reread_done_to, 20, "forward only");
    }

    /// The store's face is the model's: one writer, and what it put is
    /// what every reader gets.
    #[test]
    fn the_store_hands_one_writer_and_reads_what_it_put() {
        let (ledger, _) = Ledger::new(None, &PARTS).unwrap();
        let ledger = Arc::new(ledger);
        let store = Store::new(ledger.clone(), &[OWNER], 16);
        let mut w = store.writer().expect("the writer");
        assert!(store.writer().is_none(), "one writer");
        let put = w.put(
            write(KEY, 3, WriteOrder::UNKNOWN, 4),
            Some(Role::Pool),
            Origin::Feed,
        );
        let Put::New(at) = put else { panic!("{put:?}") };
        assert!(put.changed() && put.row() == Some(at));
        assert!(matches!(w.store().get(&KEY), Got::Present(_, 3, a) if a == at));
        assert!(matches!(
            dad_venue::Accounts::get(&store, &KEY),
            dad_venue::Held::Present(_)
        ));
        assert_eq!(
            dad_venue::Accounts::get(&store, &key(1)),
            dad_venue::Held::NotHeld
        );
        assert_eq!(store.get_at(at, &key(1)), Got::NotHeld);
        assert_eq!(store.get_at(RowId::NONE, &KEY), Got::NotHeld);
        assert_eq!(store.keys(), [KEY]);
        let report = ledger.report();
        // The two sysvars' rows and the account's, at what their shards
        // hold; its bytes at their allocation.
        let rows = report.part("store.rows").unwrap();
        assert_eq!((rows.entries, rows.bytes), (3, w.structure_bytes()));
        assert_eq!(
            report.part("store.data").unwrap().bytes,
            (TOKEN_ACCOUNT_LEN as u64 + 16).next_multiple_of(8)
        );
        assert_eq!(
            RowId::new(1023, (1 << 22) - 1).map(|r| (r.shard(), r.place())),
            Some((1023, (1 << 22) - 1))
        );
        assert_eq!(RowId::new(1024, 0), None);
    }

    /// **Forgetting**: under its bound nothing goes; over it, a cutoff is
    /// read and the oldest go first, a far array at eight times its age, a
    /// unit whole, down to 90 %; an account shared stays with the unit
    /// that still wants it, and becomes its own.
    #[test]
    fn a_sweep_forgets_the_least_fresh_first_and_keeps_what_another_unit_shares() {
        // Rows of 88 bytes and 184 of data (165 rounded up with the two
        // counts): five and the sysvars' two rows are 1,536 of 1,700.
        let mut m = bounded(1_700);
        let (a, b) = (UnitId(1), UnitId(2));
        let put = |m: &mut Model, k: Address, slot: u64| {
            m.put(write(k, slot, WriteOrder::UNKNOWN, 1), None, Origin::Feed)
        };
        // Pool a and its vault 4,000 slots old (62 buckets); pool b 1,000
        // (16 buckets), its far array 600 (10, 80 as a far array ages); a
        // mint both read, older than all.
        for (k, unit, class, slot) in [
            (key(1), a, Class::Own, 6_000),
            (key(2), a, Class::Own, 6_000),
            (key(3), b, Class::Own, 9_000),
            (key(4), b, Class::Far, 9_400),
            (key(5), a, Class::Own, 5_000),
        ] {
            m.want(k, unit, class);
            put(&mut m, k, slot);
        }
        m.want(key(5), b, Class::Own);
        let mut calls = Vec::new();
        let swept = m.sweep(4_096, &[], &mut |_| Some(0), &mut |v| {
            calls.push(v);
            Freed::NOTHING
        });
        assert_eq!(
            (swept, calls.len()),
            (Swept::default(), 0),
            "under its bound"
        );
        assert_eq!(m.held(), 1_536);
        // An account alone takes it over: 1,808 of 1,700, 279 over the
        // most that leaves room (1,529). The far array frees 272, pool a
        // 544: the cutoff is pool a's age.
        m.put(
            write(key(6), 9_990, WriteOrder::UNKNOWN, 1),
            Some(Role::Other),
            Origin::Feed,
        );
        assert_eq!(m.cutoff(279, None), 156 - 93);
        let swept = m.sweep(4_096, &[], &mut |_| Some(0), &mut |v| {
            calls.push(v);
            Freed { bytes: 7 }
        });
        let order: Vec<(UnitId, Address, Class, u64)> = calls
            .iter()
            .map(|v| (v.unit, v.key, v.class, v.age))
            .collect();
        assert_eq!(
            order,
            [
                (b, key(4), Class::Far, 600 * FAR_AGES),
                (a, key(1), Class::Own, 4_000)
            ],
            "the far array, then pool a; then under 90 %"
        );
        assert_eq!((swept.evicted, swept.rows, swept.freed), (2, 3, 14));
        assert_eq!(swept.bytes, 3 * 272);
        assert!(m.has_room());
        for (k, held) in [
            (1, false),
            (2, false),
            (3, true),
            (4, false),
            (5, true),
            (6, true),
        ] {
            assert_eq!(m.get(&key(k)) != Got::NotHeld, held, "key {k}");
        }
        // The mint is pool b's own now, and leaves with it.
        assert_eq!(m.rows[&key(5)].own_unit(), Some(b));
        assert_eq!(m.rows[&key(5)].class, Class::Own);
        let gone = m.evict(&Evicted {
            unit: b,
            key: key(3),
            class: Class::Own,
            age: 0,
        });
        assert_eq!(gone.0, 2);
        assert_eq!(m.keys(), [key(6)]);
    }

    /// The order counts what it refused, and the writes of one slot it
    /// could not order, whose last won.
    #[test]
    fn the_order_counts_what_it_refused_and_what_tied() {
        let mut m = model();
        m.want(KEY, UnitId(1), Class::Own);
        apply(&mut m, Step::Feed(10, 0, 0, 1));
        apply(&mut m, Step::Feed(10, 0, 0, 2));
        assert_eq!((m.counts().ties, m.counts().older), (1, 0));
        apply(&mut m, Step::Feed(10, 1, 5, 3));
        assert_eq!(m.counts().ties, 2, "one ordered, one not");
        apply(&mut m, Step::Feed(9, 1, 9, 4));
        apply(&mut m, Step::Read(10, 5));
        assert_eq!((m.counts().ties, m.counts().older), (2, 2));
        apply(&mut m, Step::Feed(10, 1, 6, 6));
        assert_eq!(
            (m.counts().ties, m.counts().older),
            (2, 2),
            "ordered: no tie"
        );
    }

    /// A model whose state tier may hold `state` bytes, the head at
    /// 10,000 (bucket 156).
    fn bounded(state: u64) -> Model {
        let budget = Limit::from_bytes(GIB).unwrap().budget();
        let filler = PartSpec {
            name: "test.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(budget - state),
        };
        let (ledger, _) =
            Ledger::new(Limit::from_bytes(GIB), &[PARTS[0], PARTS[1], filler]).unwrap();
        let mut m = Model::new(Arc::new(ledger), &[], 4);
        m.slot(&SlotSeen {
            slot: 10_000,
            parent: None,
            status: SlotStatus::Processed,
        });
        m
    }

    /// Puts `n`, wanted by `units` as `class`, at `slot`, of `len` bytes.
    fn held(m: &mut Model, n: u8, units: &[u32], class: Class, slot: u64, len: usize) {
        for unit in units {
            m.want(key(n), UnitId(*unit), class);
        }
        let w = AccountWrite {
            data: vec![n; len].into(),
            ..write(key(n), slot, WriteOrder::UNKNOWN, n)
        };
        m.put(w, None, Origin::Feed);
    }

    /// A unit is as fresh as the latest of its own accounts: a unit
    /// written 4,000 and 100 slots ago outlives one written 2,000 ago; an
    /// account two units share is no one's to forget.
    #[test]
    fn a_unit_is_as_fresh_as_its_freshest_own_account() {
        let mut m = bounded(2_100);
        held(&mut m, 1, &[1], Class::Own, 6_000, TOKEN_ACCOUNT_LEN);
        held(&mut m, 2, &[1], Class::Own, 9_900, TOKEN_ACCOUNT_LEN);
        held(&mut m, 3, &[2], Class::Own, 8_000, TOKEN_ACCOUNT_LEN);
        // Shared by two units, over the bound alone: no victim.
        held(&mut m, 9, &[7, 8], Class::Own, 9_990, 2_000);
        let mut calls = Vec::new();
        m.sweep(4_096, &[], &mut |_| Some(0), &mut |v| {
            calls.push((v.unit, v.age));
            Freed::NOTHING
        });
        assert_eq!(calls, [(UnitId(2), 2_000), (UnitId(1), 100)]);
        assert!(!m.has_room(), "what two units share is still held");
    }

    /// A far array that went with its unit is not handed on again, and a
    /// sweep counts the rows it let go.
    #[test]
    fn a_far_array_gone_with_its_unit_is_not_handed_again() {
        let mut m = bounded(2_100);
        held(&mut m, 1, &[1], Class::Own, 5_000, TOKEN_ACCOUNT_LEN);
        held(&mut m, 2, &[1], Class::Far, 9_990, TOKEN_ACCOUNT_LEN);
        held(&mut m, 3, &[2, 3], Class::Own, 9_999, 2_000);
        let mut calls = Vec::new();
        let swept = m.sweep(4_096, &[], &mut |_| Some(0), &mut |v| {
            calls.push((v.unit, v.class, v.age));
            Freed::NOTHING
        });
        assert_eq!(calls, [(UnitId(1), Class::Own, 5_000)]);
        assert_eq!((swept.evicted, swept.rows), (1, 2));
        assert_eq!(m.get(&key(2)), Got::NotHeld);
        // The face's sweep is the model's.
        let budget = Limit::from_bytes(GIB).unwrap().budget();
        let filler = PartSpec {
            name: "test.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(budget - 2_100),
        };
        let (ledger, _) =
            Ledger::new(Limit::from_bytes(GIB), &[PARTS[0], PARTS[1], filler]).unwrap();
        let store = Store::new(Arc::new(ledger), &[], 4);
        let mut w = store.writer().unwrap();
        w.slot(&SlotSeen {
            slot: 10_000,
            parent: None,
            status: SlotStatus::Processed,
        });
        for (n, units, class, slot, len) in [
            (1u8, &[1u32][..], Class::Own, 5_000, TOKEN_ACCOUNT_LEN),
            (2, &[1], Class::Far, 9_990, TOKEN_ACCOUNT_LEN),
            (3, &[2, 3], Class::Own, 9_999, 2_000),
        ] {
            for unit in units {
                w.want(key(n), UnitId(*unit), class);
            }
            let write = AccountWrite {
                data: vec![n; len].into(),
                ..write(key(n), slot, WriteOrder::UNKNOWN, n)
            };
            w.put(write, None, Origin::Feed);
        }
        let mut calls = 0;
        let swept = w.sweep(4_096, &mut |_| {
            calls += 1;
            Freed::NOTHING
        });
        assert_eq!((calls, swept.evicted, swept.rows), (1, 1, 2));
    }
}
