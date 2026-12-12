//! **The store's parts of the ledger, to the byte.**
//!
//! What the store holds from the allocator is two parts of the state
//! tier, [`ROWS`](crate::ROWS) and [`DATA`](crate::DATA):
//!
//! - `store.rows`: one entry a row held, and the bytes of every structure
//!   the store keeps its rows in. The chunks of rows, the lists of chunks
//!   and the tables of keys of each shard ([`Store::row_bytes`]) are
//!   charged as an admission grows them; the writer's tables (the units,
//!   the units of shared rows, the ages) and the units' use stamps are
//!   charged at the end of each call that grew or shrank them
//!   ([`Writer::settle`]). A row let go frees no structure at once: its
//!   place is the next one its shard gives, and it stays in what the
//!   store holds ([`Store::held`]), as the allocator holds it: a row given
//!   it again takes no more. A chunk none of whose rows is held is given
//!   back, and a table of keys under 1/8 full halved, once a shard let go
//!   as many places as half those it has since it last looked, or at once
//!   where nothing is left to forget ([`crate::slab`]): credited here, as
//!   the allocator is given them.
//! - `store.data`: each account's bytes, at what the allocator holds for
//!   the `Arc<[u8]>` that keeps them: their length and the two counts
//!   beside them, rounded up to 8 ([`data_bytes`]).
//!
//! Where the ledger declares it, a fixed part beside them,
//! [`SHARDS`](crate::SHARDS): each shard's first structures (its table of
//! keys as it starts, its first chunk and the list of chunks as it
//! starts), made with the shard and counted there, one entry a shard. They
//! never go, and forgetting could not give them back to the state tier:
//! 1,024 shards' are 6,356,992 bytes, which a small tier would fill with
//! first chunks and then refuse every account. Where it is not declared,
//! the store makes them as each shard needs them and counts them among the
//! rows, as it did before the part was; its ledger then lists the part
//! among those asked for and not declared ([`dad_budget::Ledger::undeclared`]),
//! which a router's start refuses.
//!
//! What else the state tier holds that forgetting does not give back: the
//! table of units and their use stamps, 52 bytes a unit number up to the
//! highest a unit was wanted by, grown by doubling and never shrunk. The
//! unit numbers are the index's places, which it gives back as its pools
//! leave: the table is as long as the most pools the index held at once,
//! and a few places waiting to be given back, whatever the number of
//! pools that came and went. Counted among the rows, it fills no tier
//! that held those pools; a store whose units are numbered otherwise,
//! ever higher, would see its table grow until it refuses, as the
//! shards' first chunks did.
//!
//! So between two calls the ledger equals a recount of what the store
//! holds ([`Writer::structure_bytes`] and the rows' data), which equals
//! the allocator's own count of it. Nothing is charged at a figure drawn
//! once and kept: a constant a row is right at one size of store only.

use std::sync::atomic::Ordering;

use crate::api::{Store, Writer, DATA_BYTES};
use crate::row::Row;

/// **What a row's place weighs**: the row itself. A place let go is room
/// for the next row of its shard, which takes no more from the allocator.
pub const PLACE: u64 = std::mem::size_of::<Row>() as u64;

/// **What the allocator holds for an account of `len` bytes** kept as an
/// `Arc<[u8]>`: the bytes and the two counts, rounded up to the eight an
/// allocation of the counts is aligned to.
pub fn data_bytes(len: usize) -> u64 {
    (len as u64 + DATA_BYTES).next_multiple_of(8)
}

impl Store {
    /// **A row was made**, its shard grown by `grown` bytes, the places
    /// it has free `free` before and after: one fewer where the row took a
    /// place let go, more where a chunk given back was made again.
    pub(crate) fn made_row(&self, grown: u64, free: (u32, u32)) {
        if let Some(part) = self.rows_part {
            self.ledger.charge(part, 1, grown);
        }
        let (was, now) = free;
        if now >= was {
            self.free.fetch_add(u64::from(now - was), Ordering::Relaxed);
        } else {
            self.free.fetch_sub(u64::from(was - now), Ordering::Relaxed);
        }
    }

    /// **A shard gave back `bytes`** of its structures, and `places` free
    /// places with them: credited.
    pub(crate) fn gave_back(&self, bytes: u64, places: u32) {
        if let Some(part) = self.rows_part {
            if bytes > 0 {
                self.ledger.credit(part, 0, bytes);
            }
        }
        self.free.fetch_sub(u64::from(places), Ordering::Relaxed);
    }

    /// **A row was let go to make room**, with `data` bytes of the
    /// account's: one row and its bytes evicted, its place free.
    pub(crate) fn let_go(&self, data: u64) {
        if let Some(part) = self.rows_part {
            self.ledger.evicted(part, 1, 0);
        }
        if let Some(part) = self.data_part {
            self.ledger.evicted(part, u32::from(data > 0), data);
        }
        self.free.fetch_add(1, Ordering::Relaxed);
    }

    /// **A row awaiting its bytes was let go by what wanted it**
    /// ([`Writer::unwant`]): one row credited, not evicted, for nothing
    /// was forgotten to make room; its place free. It held no bytes, and
    /// no list of the ages had it.
    pub(crate) fn unwanted_row(&self) {
        if let Some(part) = self.rows_part {
            self.ledger.credit(part, 1, 0);
        }
        self.free.fetch_add(1, Ordering::Relaxed);
    }

    /// The places let go and not given again, in every shard.
    pub fn free_places(&self) -> u64 {
        self.free.load(Ordering::Relaxed)
    }

    /// **What the state tier holds**, every state part's bytes together,
    /// a place let go among them: what the store weighs against the
    /// tier's bound. A free place is memory the allocator holds for the
    /// store; it is no room, and a row given it again takes no more. A
    /// chunk of places none of which is held is given back, and is no
    /// longer held.
    pub fn held(&self) -> u64 {
        self.ledger.state_bytes()
    }
}

impl Writer<'_> {
    /// **The bytes of every structure the store keeps its rows in**: the
    /// shards' ([`Store::row_bytes`]) but their first structures where
    /// they are a fixed part, the use stamps, and the writer's tables.
    /// Between two calls, what `store.rows` holds.
    pub fn structure_bytes(&self) -> u64 {
        (self.store.row_bytes() - self.store.fixed) + self.store.uses.bytes() + self.tables()
    }

    /// The bytes of the writer's own tables.
    fn tables(&self) -> u64 {
        self.units.bytes()
            + self.ages.bytes()
            + self.places.bytes()
            + (self.stale.capacity() * std::mem::size_of::<u32>()
                + self.stamped.capacity() * std::mem::size_of::<u32>()
                + self.deferred.capacity() * std::mem::size_of::<(usize, u64, u64)>())
                as u64
    }

    /// **The end of a call**: the units quoted since, and those an own
    /// row's earlier write may have made less fresh, filed again where
    /// they are now as fresh; then [`Writer::settle_admitted`].
    pub(crate) fn settle(&mut self) {
        self.refile();
        self.settle_admitted();
    }

    /// **The end of an admission**: the ages' lists that hold too many
    /// entries gone stale are made short again, then what the writer's
    /// tables and the use stamps grew or shrank by is charged or credited.
    /// Nothing is filed again: what that takes from the allocator is made
    /// room for at the next call's start.
    pub(crate) fn settle_admitted(&mut self) {
        self.compact();
        self.charge_tables();
    }

    /// The units quoted since the last call, and those whose latest own
    /// write is to be read again from their rows, filed again.
    pub(crate) fn refile(&mut self) {
        self.drain_uses();
        while let Some(unit) = self.stale.pop() {
            self.refresh(unit);
        }
    }

    /// **What the writer's tables and the use stamps grew or shrank by**,
    /// charged or credited to the rows' part.
    pub(crate) fn charge_tables(&mut self) {
        let now = self.tables() + self.store.uses.bytes();
        if let Some(part) = self.store.rows_part {
            if now > self.charged {
                self.store.ledger.charge(part, 0, now - self.charged);
            } else if now < self.charged {
                self.store.ledger.credit(part, 0, self.charged - now);
            }
        }
        self.charged = now;
    }
}
