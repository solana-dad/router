//! **A shard**: its rows, in chunks that never move; the table of their
//! keys; the list of its free places; and the one lock it is read and
//! written under.
//!
//! A shard's rows are chunks of [`CHUNK`] rows, made one at a time as the
//! shard fills: a row never moves, and what a shard holds beyond its rows
//! is at most one chunk not yet full. A place let go goes on the shard's
//! free list (through the row's `filed`) and is the next one given.
//!
//! **A chunk no row of which is held is given back** ([`Shard::give_back`]),
//! and the table of keys halved while it is under 1/8 full: not at every
//! place let go, but once as many were let go since the last look as half
//! the places the shard has, and two chunks' worth at least, so that a
//! shard whose rows come and go does not give back a chunk to make it
//! again at the next admission; or at once, where the store has nothing
//! left to forget ([`Shard::give_back_all`]). A chunk given back is an
//! empty one in its place: the places of the others do not move, and
//! the next admission that finds no place free and no new one in the last
//! chunk makes it again. The free list is laid again from the lowest
//! place, which is the next one given: the rows that come after fill the
//! chunks that still hold rows, and those above are left to be given
//! back. A shard's first structures, where they are a fixed part, are
//! never given back.
//!
//! **No thread holds two locks.** Each call of the store takes one shard's
//! lock, reads or writes that shard alone, and lets it go before it takes
//! another, calling nothing of anyone else's in between: a module that
//! reads the store from within a read never waits on itself. A debug build
//! holds it: a thread that takes a lock while it holds one panics.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use dad_venue::Address;

use crate::api::RowId;
use crate::keys::{Found, Table};
use crate::row::{Row, State};

/// The rows of a chunk.
pub(crate) const CHUNK: usize = 64;

/// **What a shard's first structures take from the allocator**: its table
/// of keys as it starts, its first chunk of rows, and the list of chunks as
/// it starts, room for four. A shard made with them ([`Shard::new`]) never
/// takes them again: they are a fixed cost of the store, a shard each.
pub(crate) const FIRST_BYTES: u64 = (crate::keys::FIRST * std::mem::size_of::<u64>()
    + CHUNK * std::mem::size_of::<Row>()
    + 4 * std::mem::size_of::<Box<[Row]>>()) as u64;

/// **A shard of the store.**
#[derive(Debug)]
pub(crate) struct Shard {
    keys: Table,
    chunks: Vec<Box<[Row]>>,
    /// Places given out so far: the next new one.
    made: u32,
    /// The first free place + 1; 0: none.
    free: u32,
    /// The places on the free list.
    free_count: u32,
    /// The places let go since the last look for chunks to give back.
    released: u32,
    /// The chunks given back, empty in their places.
    given: u32,
    /// Whether its first structures are a fixed part's: never given back.
    first: bool,
    /// The owners of rows whose owner has no number ([`crate::owners`]),
    /// by place.
    pub overflow: BTreeMap<u32, Address>,
    /// The rows whose key a find compared: what a test counts.
    #[cfg(test)]
    pub reads: std::sync::atomic::AtomicU64,
}

impl Shard {
    /// A shard of no row; with its first chunk made where `first`
    /// ([`FIRST_BYTES`]), else made as its first row is.
    pub fn new(first: bool) -> Shard {
        let mut chunks = Vec::new();
        if first {
            chunks.reserve_exact(4);
            chunks.push((0..CHUNK).map(|_| Row::free(0)).collect());
        }
        Shard {
            keys: Table::new(),
            chunks,
            made: 0,
            free: 0,
            free_count: 0,
            released: 0,
            given: 0,
            first,
            overflow: BTreeMap::new(),
            #[cfg(test)]
            reads: Default::default(),
        }
    }

    pub fn row(&self, place: u32) -> Option<&Row> {
        let place = place as usize;
        self.chunks.get(place / CHUNK)?.get(place % CHUNK)
    }

    pub fn row_mut(&mut self, place: u32) -> Option<&mut Row> {
        let place = place as usize;
        self.chunks.get_mut(place / CHUNK)?.get_mut(place % CHUNK)
    }

    /// Whether the row at `place` holds `key`.
    fn is(&self, place: u32, key: &Address) -> bool {
        #[cfg(test)]
        self.reads
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.row(place)
            .is_some_and(|row| row.key == *key && row.state() != State::Free)
    }

    /// **Where `key` is**, its tag `tag`: a row compared only where a slot
    /// of the table has the tag.
    pub fn find(&self, tag: u32, key: &Address) -> Option<Found> {
        self.keys.find(tag, |place| self.is(place, key))
    }

    /// **A row for `key`**, not found under `tag`, awaiting bytes: a free
    /// place, else a new one in the last chunk, else the first of a chunk
    /// given back and made again (its other places free), else one of a
    /// new chunk. `None` where the shard has [`RowId::PLACES`] rows: a
    /// refusal, which the caller counts.
    pub fn admit(&mut self, tag: u32, key: Address) -> Option<u32> {
        let place = if self.free != 0 {
            let place = self.free - 1;
            self.free = self.row(place).map_or(0, |row| row.filed);
            self.free_count -= 1;
            place
        } else if (self.made as usize) < self.chunks.len() * CHUNK {
            self.made += 1;
            self.made - 1
        } else if let Some(at) = (self.given > 0)
            .then(|| self.chunks.iter().position(|c| c.is_empty()))
            .flatten()
        {
            self.chunks[at] = (0..CHUNK).map(|_| Row::free(0)).collect();
            self.given -= 1;
            let first = (at * CHUNK) as u32;
            for place in (first + 1..first + CHUNK as u32).rev() {
                self.push_free(place);
            }
            first
        } else {
            if self.made >= RowId::PLACES {
                return None;
            }
            self.chunks.push((0..CHUNK).map(|_| Row::free(0)).collect());
            self.made += 1;
            self.made - 1
        };
        let row = self.row_mut(place)?;
        *row = Row::free(0);
        row.key = key;
        row.flags.set_state(State::Awaiting);
        self.keys.insert(tag, place);
        Some(place)
    }

    /// **Lets the row found at `found` go**, its place onto the free list;
    /// its bytes are handed back, for the caller to free with no lock held.
    pub fn release(&mut self, found: Found) -> Option<Arc<[u8]>> {
        self.keys.remove(found);
        self.overflow.remove(&found.place);
        let row = self.row_mut(found.place)?;
        let data = row.data.take();
        self.push_free(found.place);
        self.released = self.released.saturating_add(1);
        data
    }

    /// `place`, free, first on the free list.
    fn push_free(&mut self, place: u32) {
        let next = self.free;
        if let Some(row) = self.row_mut(place) {
            *row = Row::free(next);
            self.free = place + 1;
            self.free_count += 1;
        }
    }

    /// Whether a place let go waits to be given again.
    #[cfg(test)]
    pub fn has_free(&self) -> bool {
        self.free != 0
    }

    /// The places let go that wait to be given again.
    pub fn free_count(&self) -> u32 {
        self.free_count
    }

    /// **Gives back what the shard no longer needs**, once enough places
    /// were let go since the last look (see the [module](self)): each
    /// chunk no row of which is held, and half the table of keys while
    /// it would be under 1/8 full. The places taken off the free list.
    pub fn give_back(&mut self) -> u32 {
        let places = (self.chunks.len() - self.given as usize) * CHUNK;
        let enough = (2 * CHUNK).max(places / 2);
        if (self.released as usize) < enough || (self.free_count as usize) < 2 * CHUNK {
            return 0;
        }
        self.give_back_all()
    }

    /// [`Shard::give_back`], however few places were let go.
    pub fn give_back_all(&mut self) -> u32 {
        self.released = 0;
        let was = self.free_count;
        let keep = usize::from(self.first);
        let mut gave = false;
        for chunk in self.chunks.iter_mut().skip(keep) {
            if !chunk.is_empty() && chunk.iter().all(|row| row.state() == State::Free) {
                *chunk = Box::new([]);
                self.given += 1;
                gave = true;
            }
        }
        if gave {
            while self.chunks.last().is_some_and(|c| c.is_empty()) {
                self.chunks.pop();
                self.given -= 1;
            }
            self.made = self.made.min((self.chunks.len() * CHUNK) as u32);
            let least = self.chunks.len().max(4);
            if self.chunks.capacity() > 2 * least {
                self.chunks.shrink_to(least);
            }
            // The free list again, the lowest place first.
            self.free = 0;
            self.free_count = 0;
            for place in (0..self.made).rev() {
                if self
                    .row(place)
                    .is_some_and(|row| row.state() == State::Free)
                {
                    self.push_free(place);
                }
            }
        }
        self.keys.shrink();
        was - self.free_count
    }

    /// **The most an admission can take from the allocator now**: a
    /// chunk and the list of chunks doubled where no place is free, and
    /// the table doubled where one more key would fill it past 7/8. What
    /// is taken is charged as it is ([`Shard::bytes`]); this is what room
    /// is made for before.
    pub fn most_for_one(&self) -> u64 {
        let mut most = 0;
        if self.free == 0 && self.made as usize == self.chunks.len() * CHUNK {
            most += (CHUNK * std::mem::size_of::<Row>()) as u64;
            if self.given == 0 && self.chunks.len() == self.chunks.capacity() {
                let list = self.chunks.capacity().max(4) * std::mem::size_of::<Box<[Row]>>();
                most += list as u64;
            }
        }
        if (self.keys.len() as usize + 1) * 8 > self.keys.capacity() * 7 {
            most += (self.keys.capacity() * std::mem::size_of::<u64>()) as u64;
        }
        most
    }

    /// Every place given out, free or not, and its row: none of a chunk
    /// given back.
    pub fn rows(&self) -> impl Iterator<Item = (u32, &Row)> {
        self.chunks
            .iter()
            .enumerate()
            .flat_map(|(at, chunk)| {
                chunk
                    .iter()
                    .enumerate()
                    .map(move |(i, row)| ((at * CHUNK + i) as u32, row))
            })
            .take_while(|(place, _)| *place < self.made)
    }

    /// The keys it holds.
    #[cfg(test)]
    pub fn len(&self) -> u32 {
        self.keys.len()
    }

    /// **The bytes its rows and their keys hold from the allocator**: its
    /// chunks, the list of them, and its table. The owners of the
    /// overflow are not counted: there are none below 65,535 owners.
    pub fn bytes(&self) -> u64 {
        let made = self.chunks.len() - self.given as usize;
        let chunks = made * CHUNK * std::mem::size_of::<Row>();
        let list = self.chunks.capacity() * std::mem::size_of::<Box<[Row]>>();
        let table = self.keys.capacity() * std::mem::size_of::<u64>();
        (chunks + list + table) as u64
    }
}

/// **A shard behind its lock**, and the count of the writer's takes of
/// every shard, which it shares with the others ([`Store::writes`]).
///
/// [`Store::writes`]: crate::Store::writes
#[derive(Debug)]
pub(crate) struct Locked(RwLock<Shard>, Arc<AtomicU64>);

impl Locked {
    /// A shard, its first chunk made where `first` ([`Shard::new`]).
    pub fn new(writes: Arc<AtomicU64>, first: bool) -> Locked {
        Locked(RwLock::new(Shard::new(first)), writes)
    }

    /// The shard to read: one lock, which the guard holds.
    pub fn read(&self) -> Guard<RwLockReadGuard<'_, Shard>> {
        one::take();
        Guard(self.0.read().unwrap_or_else(PoisonError::into_inner))
    }

    /// The shard to write: the writer's, counted before it is taken, so
    /// that a reader that reads what the writer changed under it reads the
    /// count moved after.
    pub fn write(&self) -> Guard<RwLockWriteGuard<'_, Shard>> {
        self.1.fetch_add(1, Ordering::Release);
        one::take();
        Guard(self.0.write().unwrap_or_else(PoisonError::into_inner))
    }
}

/// A shard's lock, held: the thread holds no other while it lives.
pub(crate) struct Guard<G>(G);

impl<G: Deref<Target = Shard>> Deref for Guard<G> {
    type Target = Shard;

    fn deref(&self) -> &Shard {
        &self.0
    }
}

impl<G: DerefMut<Target = Shard>> DerefMut for Guard<G> {
    fn deref_mut(&mut self) -> &mut Shard {
        &mut self.0
    }
}

impl<G> Drop for Guard<G> {
    fn drop(&mut self) {
        one::give();
    }
}

/// One lock a thread: what a debug build holds each thread to.
#[cfg(debug_assertions)]
mod one {
    use std::cell::Cell;

    thread_local! {
        static HELD: Cell<bool> = const { Cell::new(false) };
    }

    pub fn take() {
        let twice = HELD.with(|held| held.replace(true));
        assert!(
            !twice,
            "a thread took a lock of the store while it held another"
        );
    }

    pub fn give() {
        HELD.with(|held| held.set(false));
    }
}

#[cfg(not(debug_assertions))]
mod one {
    pub fn take() {}

    pub fn give() {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Hasher;

    fn key(n: u32) -> Address {
        let mut k = [0u8; 32];
        k[..4].copy_from_slice(&n.to_le_bytes());
        Address::new_from_array(k)
    }

    /// **A place let go is the next given**, its key found no more, and a
    /// row never moves while the shard grows.
    #[test]
    fn a_place_let_go_is_given_again_and_rows_never_move() {
        let hasher = Hasher::with_secret([3; 5]);
        let mut shard = Shard::new(false);
        let tag = |k: &Address| Hasher::tag(hasher.hash(k));
        let first = shard.admit(tag(&key(0)), key(0)).unwrap();
        let at = shard.row(first).unwrap() as *const Row as usize;
        for n in 1..1_000 {
            assert_eq!(shard.admit(tag(&key(n)), key(n)), Some(n));
        }
        assert_eq!(shard.row(first).unwrap() as *const Row as usize, at);
        assert_eq!(shard.len(), 1_000);
        for n in [5, 700, 9] {
            let found = shard.find(tag(&key(n)), &key(n)).unwrap();
            shard.row_mut(found.place).unwrap().data = Some(Arc::from(&[1u8][..]));
            assert!(shard.release(found).is_some());
            assert!(shard.find(tag(&key(n)), &key(n)).is_none());
        }
        // Last let go, first given.
        for (n, place) in [(2_000, 9), (2_001, 700), (2_002, 5), (2_003, 1_000)] {
            assert_eq!(shard.admit(tag(&key(n)), key(n)), Some(place));
        }
        assert_eq!(shard.rows().count(), 1_001);
        assert_eq!(
            shard.bytes(),
            (16 * CHUNK * 88 + 16 * 16 + 2_048 * 8) as u64,
            "16 chunks, a list of 16, a table of 2,048"
        );
    }

    /// **A chunk no row of which is held is given back**, once as many
    /// places were let go as half the shard's: not before. The rows held
    /// do not move and are found, the table is halved under 1/8 full, the
    /// free list starts again from the lowest place, and a chunk given
    /// back is made again once no place is free. A shard whose rows come
    /// and go at a steady count gives back no chunk it then makes again.
    ///
    /// Red (nothing given back): the bytes of 1,000 rows' chunks and
    /// table held for ten rows.
    #[test]
    fn a_chunk_no_row_holds_is_given_back_and_made_again() {
        let hasher = Hasher::with_secret([5; 5]);
        let tag = |k: &Address| Hasher::tag(hasher.hash(k));
        let mut shard = Shard::new(false);
        for n in 0..1_000 {
            assert_eq!(shard.admit(tag(&key(n)), key(n)), Some(n));
        }
        let full = shard.bytes();
        let release = |shard: &mut Shard, n: u32| {
            let found = shard.find(tag(&key(n)), &key(n)).unwrap();
            shard.release(found);
        };
        // Ten kept, in chunks 0, 1, 3, 4, 6, 7, 9, 10, 12 and 14.
        let kept: Vec<u32> = (0..10).map(|n| n * 100).collect();
        let gone: Vec<u32> = (0..1_000).filter(|n| n % 100 != 0).collect();
        for &n in &gone[..400] {
            release(&mut shard, n);
        }
        assert_eq!(shard.give_back(), 0, "400 let go of 1,000: not yet");
        assert_eq!(shard.bytes(), full);
        for &n in &gone[400..] {
            release(&mut shard, n);
        }
        assert_eq!(shard.free_count(), 990);
        let places = shard.give_back();
        // Six chunks hold none of the ten: 2, 5, 8, 11, 13, 15, the last
        // of which is given back from the end of the list.
        assert_eq!(places, 6 * 64 - 24, "the last chunk had 40 places");
        assert_eq!(shard.free_count(), 990 - places);
        assert_eq!(
            shard.bytes(),
            (10 * CHUNK * 88 + 16 * 16 + 64 * 8) as u64,
            "ten chunks, a list of 16, a table of 64"
        );
        for &n in &kept {
            assert_eq!(shard.find(tag(&key(n)), &key(n)).map(|f| f.place), Some(n));
        }
        // The lowest place is given first; once none is free, the lowest
        // chunk given back is made again.
        assert_eq!(shard.admit(tag(&key(5_000)), key(5_000)), Some(1));
        for n in 5_001..5_000 + shard.free_count() + 1 {
            shard.admit(tag(&key(n)), key(n)).unwrap();
        }
        assert_eq!(shard.free_count(), 0);
        assert_eq!(shard.admit(tag(&key(9_000)), key(9_000)), Some(2 * 64));
        assert_eq!(shard.free_count(), 63);
        // Steady: one in, one out, ten thousand times.
        let before = shard.bytes();
        let mut gave = 0;
        for n in 10_000..20_000 {
            shard.admit(tag(&key(n)), key(n)).unwrap();
            release(&mut shard, n);
            gave += shard.give_back();
        }
        assert_eq!(
            (gave, shard.bytes()),
            (0, before),
            "no chunk given back to be made again"
        );
        // A shard's first structures, a fixed part's, are never given back.
        let mut first = Shard::new(true);
        for n in 0..200 {
            first.admit(tag(&key(n)), key(n)).unwrap();
        }
        for n in 0..200 {
            release(&mut first, n);
        }
        first.give_back_all();
        assert_eq!(first.bytes(), FIRST_BYTES);
        assert_eq!(first.admit(tag(&key(0)), key(0)), Some(0));
    }

    /// **The doubling of a shard's table reads no row**: 100,000 keys of
    /// distinct tags, each looked for and then laid, through every
    /// doubling, compare no row; finding each again compares its own.
    #[test]
    fn a_key_table_doubles_reading_no_row() {
        let hasher = Hasher::with_secret([11, 12, 13, 14, 15]);
        let mut tags = std::collections::BTreeSet::new();
        let keys: Vec<Address> = (0..)
            .map(key)
            .filter(|k| tags.insert(Hasher::tag(hasher.hash(k))))
            .take(100_000)
            .collect();
        let mut shard = Shard::new(false);
        let reads = |shard: &Shard| shard.reads.load(std::sync::atomic::Ordering::Relaxed);
        let mut sizes = std::collections::BTreeSet::new();
        for k in &keys {
            let tag = Hasher::tag(hasher.hash(k));
            assert!(shard.find(tag, k).is_none());
            shard.admit(tag, *k).unwrap();
            sizes.insert(shard.keys.capacity());
        }
        assert!(sizes.len() >= 12, "doubled {} times", sizes.len() - 1);
        assert_eq!(reads(&shard), 0, "no row read to lay a key or to double");
        for (place, k) in keys.iter().enumerate() {
            let found = shard.find(Hasher::tag(hasher.hash(k)), k);
            assert_eq!(found.map(|f| f.place), Some(place as u32));
        }
        assert_eq!(reads(&shard), keys.len() as u64, "one row read a key found");
    }

    /// **A thread that takes a second lock panics**, in a debug build.
    #[test]
    #[cfg(debug_assertions)]
    fn a_second_lock_on_one_thread_panics() {
        let (a, b) = (
            Locked::new(Arc::default(), false),
            Locked::new(Arc::default(), false),
        );
        drop(a.write());
        let held = a.read();
        let second = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = b.read();
        }));
        assert!(second.is_err(), "a second lock was taken");
        drop(held);
        one::give();
        drop(b.write());
    }
}
