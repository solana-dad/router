//! **The ages**: what the store may forget, by class and by how fresh,
//! in buckets of 64 slots, and the cutoff read from them.
//!
//! Three classes: units and accounts alone ([`OWN`]), which age as the
//! chain does; far arrays ([`FAR`]), which age eight times as fast
//! ([`FAR_AGES`](crate::FAR_AGES)); and what a follower holds of a unit
//! beside its rows, its state ([`STATE`]), filed with the unit and aging
//! twice as fast ([`STATE_AGES`](crate::STATE_AGES)). Each bucket holds, per class, the
//! bytes forgetting what is filed there frees, how many things are filed
//! there, and a list of them: a unit by its number, a row by its place.
//! A bucket is a slot's 64th, counted from slot 0; the writer keeps the
//! 32,768 buckets up to the latest one it filed or the head reached, and
//! one bucket for everything older. Bytes are moved as things change, so
//! the figures are exact at every moment; a list is not: what moved
//! leaves its entry behind, read as gone when it is reached, and a list
//! with more such entries than twice what it holds is made short again at
//! the end of the call. The buckets kept and the lists of everything older
//! grow in one step, by one rule, so that what filing at any age takes is
//! known before it is done ([`Ages::most_for`]): what an admission makes
//! room for.
//!
//! **The cutoff** ([`Ages::cutoff`]): an age `A`, in buckets, such that
//! what is filed at least `A` old (units and accounts alone), at least
//! `A/2` old (states) and at least `A/8` old (far arrays) is the least
//! that frees what is asked, walking
//! from the oldest. **Each class is walked** from the oldest bucket on
//! with a cursor that stays where a sweep left it, and goes back when
//! something is filed behind it.

use std::collections::VecDeque;

use crate::api::{FAR_AGES, STATE_AGES};

/// Units and accounts alone.
pub(crate) const OWN: usize = 0;
/// Far arrays.
pub(crate) const FAR: usize = 1;
/// What a follower holds of a unit beside its rows: its state.
pub(crate) const STATE: usize = 2;
/// Every class, in the order a tie of ages is taken: what is cheapest to
/// have again first.
pub(crate) const CLASSES: [usize; 3] = [FAR, STATE, OWN];

/// The slots of a bucket.
pub const BUCKET_SLOTS: u64 = 64;
/// **The buckets kept one by one**: past them, one bucket holds the rest.
pub const WINDOW: u64 = 32_768;

/// An entry that is a unit's number, not a row's place.
pub(crate) const UNIT_ENTRY: u64 = 1 << 32;

/// A cursor at the bucket of everything older.
pub(crate) const OLDER: u64 = 0;
/// A cursor past the freshest bucket.
pub(crate) const END: u64 = u64::MAX;

/// The bucket of `slot`.
pub(crate) fn bucket_of(slot: u64) -> u64 {
    slot / BUCKET_SLOTS
}

/// How much faster a class ages.
fn factor(class: usize) -> u64 {
    match class {
        FAR => FAR_AGES,
        STATE => STATE_AGES,
        _ => 1,
    }
}

/// **One bucket**: per class, the bytes filed, how many things, and the
/// list of them.
#[derive(Debug, Default)]
pub(crate) struct Bucket {
    pub bytes: [u64; 3],
    pub live: [u32; 3],
    pub list: [Vec<u64>; 3],
}

/// **The ages** (see the [module](self)).
#[derive(Debug, Default)]
pub(crate) struct Ages {
    ring: VecDeque<Bucket>,
    /// The bucket of `ring[0]`.
    front: u64,
    /// The head's bucket, as far as it was reached.
    head: u64,
    older: Bucket,
    /// Per class, where the walk is: [`OLDER`], a bucket plus one, or
    /// [`END`].
    cursor: [u64; 3],
    /// The lists to make short again, by class and place.
    dirty: Vec<(usize, u64)>,
    /// What the lists hold from the allocator.
    lists: u64,
}

/// **The room a list or the ring grows to** to hold `need` where it has
/// room for `cap`: twice its room, what is needed, or 4, whichever is
/// most; its room where that is enough. The ring and the lists of
/// everything older grow to it in one step, so that [`Ages::most_for`]
/// says what they take to the byte; a list a push grows takes the same.
fn grown(cap: usize, need: usize) -> usize {
    if need <= cap {
        cap
    } else {
        need.max(2 * cap).max(4)
    }
}

/// **The most buckets the ring has room for**: twice the window. Reaching
/// the head and a bucket together never needs more (the window kept,
/// and less than a window made at the fresh end before what is past it
/// folds), so the ring grows by [`grown`] to at most this: what the ring
/// takes is never more than [`RING_MOST`] bytes.
const RING_ROOM: usize = 2 * WINDOW as usize;

/// **The most the ring of buckets takes from the allocator**: room for
/// [`RING_ROOM`] buckets.
pub(crate) const RING_MOST: u64 = (RING_ROOM * std::mem::size_of::<Bucket>()) as u64;

/// What the ring grows to, from room for `cap` to hold `need` buckets.
fn ring_grown(cap: usize, need: usize) -> usize {
    grown(cap, need).min(RING_ROOM.max(cap))
}

/// What filing at a bucket does to the buckets kept one by one
/// ([`Ages::reach_for`]).
#[derive(Debug, Clone, Copy)]
struct Reach {
    /// What is kept goes into the bucket of everything older first: the
    /// head is a window past the freshest kept.
    restart: bool,
    /// The buckets made at the fresh end to reach the head and the bucket.
    back: u64,
    /// The oldest kept that go into the bucket of everything older.
    folds: u64,
    /// The buckets made at the old end to reach the bucket; `None`: it is
    /// a window older than the freshest, and in the bucket of everything
    /// older.
    front: Option<u64>,
    /// Whether the bucket's place is one made by the filing.
    made: bool,
    /// The most buckets the ring holds on the way.
    peak: u64,
}

fn vec_bytes(v: &Vec<u64>) -> u64 {
    (v.capacity() * std::mem::size_of::<u64>()) as u64
}

impl Ages {
    /// What the ages hold from the allocator.
    pub fn bytes(&self) -> u64 {
        (self.ring.capacity() * std::mem::size_of::<Bucket>()
            + self.dirty.capacity() * std::mem::size_of::<(usize, u64)>()) as u64
            + self.lists
    }

    /// The freshest bucket kept one by one.
    fn back(&self) -> Option<u64> {
        (!self.ring.is_empty()).then(|| self.front + self.ring.len() as u64 - 1)
    }

    /// **Where `bucket` is**: [`OLDER`], or the bucket plus one.
    pub fn place(&self, bucket: u64) -> u64 {
        if self.ring.is_empty() || bucket < self.front {
            OLDER
        } else {
            bucket + 1
        }
    }

    fn at(&mut self, place: u64) -> Option<&mut Bucket> {
        if place == OLDER {
            return Some(&mut self.older);
        }
        let i = (place - 1).checked_sub(self.front)?;
        self.ring.get_mut(i as usize)
    }

    fn at_ref(&self, place: u64) -> Option<&Bucket> {
        if place == OLDER {
            return Some(&self.older);
        }
        let i = (place - 1).checked_sub(self.front)?;
        self.ring.get(i as usize)
    }

    /// The oldest bucket kept one by one goes into the one of everything
    /// older, whose lists grow by the rule of [`grown`].
    fn fold(&mut self) {
        let Some(mut gone) = self.ring.pop_front() else {
            return;
        };
        let place = self.front + 1;
        self.front += 1;
        for class in CLASSES {
            self.older.bytes[class] += gone.bytes[class];
            self.older.live[class] += gone.live[class];
            let list = std::mem::take(&mut gone.list[class]);
            self.lists -= vec_bytes(&list);
            let older = &mut self.older.list[class];
            let was = vec_bytes(older);
            let cap = grown(older.capacity(), older.len() + list.len());
            if cap > older.capacity() {
                older.reserve_exact(cap - older.len());
            }
            older.extend(list);
            self.lists = self.lists - was + vec_bytes(&self.older.list[class]);
            if self.cursor[class] == place {
                self.cursor[class] = OLDER;
            }
        }
    }

    /// **What filing at `bucket` does to the buckets kept one by one**,
    /// worked out before it is done: [`Ages::make`] does it, and
    /// [`Ages::most_for`] says what it takes.
    fn reach_for(&self, bucket: u64) -> Reach {
        let top = bucket.max(self.head);
        let len = self.ring.len() as u64;
        // Once they reach the head: whether they start anew, the buckets
        // made at the fresh end, the oldest that fold, and the oldest and
        // freshest kept.
        let (restart, back, folds, first, last) = match self.back() {
            None => (false, 1, 0, top, top),
            Some(b) if top > b && top - b >= WINDOW => (true, 1, len, top, top),
            Some(b) if top > b => {
                let folds = (len + top - b).saturating_sub(WINDOW);
                (false, top - b, folds, self.front + folds, top)
            }
            Some(b) => (false, 0, 0, self.front, b),
        };
        let front = if bucket >= first {
            Some(0)
        } else if last - bucket >= WINDOW {
            None
        } else {
            Some(first - bucket)
        };
        // Its place is made where it is past the freshest kept (where what
        // is kept starts anew, it is), or older than the oldest.
        let made = match front {
            None => false,
            Some(f) => f > 0 || self.back().is_none_or(|b| bucket > b),
        };
        let peak = if restart || self.ring.is_empty() {
            1 + front.unwrap_or(0)
        } else {
            len + back + front.unwrap_or(0)
        };
        Reach {
            restart,
            back,
            folds,
            front,
            made,
            peak,
        }
    }

    /// **The place of `bucket`, made**: the buckets kept one by one reach
    /// the head and it, where it is fresher than all, or within
    /// [`WINDOW`] of the freshest; else it is older. The ring grows once,
    /// by the rule of [`grown`], to the most buckets it holds on the way.
    fn make(&mut self, bucket: u64) -> u64 {
        let reach = self.reach_for(bucket);
        let cap = ring_grown(self.ring.capacity(), reach.peak as usize);
        if cap > self.ring.capacity() {
            self.ring.reserve_exact(cap - self.ring.len());
        }
        if reach.restart {
            while !self.ring.is_empty() {
                self.fold();
            }
        }
        if self.ring.is_empty() {
            self.front = bucket.max(self.head);
            self.ring.push_back(Bucket::default());
        } else {
            for _ in 0..reach.back {
                self.ring.push_back(Bucket::default());
            }
            while self.ring.len() as u64 > WINDOW {
                self.fold();
            }
        }
        let Some(front) = reach.front else {
            return OLDER;
        };
        for _ in 0..front {
            self.ring.push_front(Bucket::default());
        }
        self.front -= front;
        bucket + 1
    }

    /// **The head reached `bucket`**: nothing is made for it, so that the
    /// slot lane takes nothing from the allocator. The buckets kept one by
    /// one reach the head when something is next filed, which an admission
    /// makes room for ([`Ages::most_for`]); meanwhile a bucket kept is as
    /// old as the head says, no older than the bucket of everything older.
    pub fn reach(&mut self, bucket: u64) {
        self.head = self.head.max(bucket);
        self.trim();
    }

    /// **The oldest buckets kept that hold nothing go**, but the freshest:
    /// what is kept one by one reaches from the oldest thing filed to the
    /// head, and no further back. Their lists hold only entries gone stale.
    pub fn trim(&mut self) {
        while self.ring.len() > 1 {
            let empty = self
                .ring
                .front()
                .is_some_and(|b| b.live == [0; 3] && b.bytes == [0; 3]);
            if !empty {
                break;
            }
            if let Some(gone) = self.ring.pop_front() {
                for class in CLASSES {
                    self.lists -= vec_bytes(&gone.list[class]);
                }
            }
            self.front += 1;
        }
        let len = self.ring.len();
        if self.ring.capacity() > 4 * len + 64 {
            self.ring.shrink_to(2 * len + 16);
        }
    }

    /// **What the ring takes to reach as `reach` says**: its room grown by
    /// [`ring_grown`], the rule [`Ages::make`] grows it by.
    fn ring_for(&self, reach: &Reach) -> u64 {
        let cap = self.ring.capacity();
        ((ring_grown(cap, reach.peak as usize) - cap) * std::mem::size_of::<Bucket>()) as u64
    }

    /// **The most filing twice at `bucket` can take from the allocator**:
    /// the ring grown to the most buckets it holds on the way (see
    /// [`Ages::make`]), the lists of everything older grown by those that
    /// fold into them, each class's list where it is filed doubled (a new
    /// bucket's made), and the list of lists to make short doubled. What an
    /// admission makes room for beside what it puts; nothing freed on the
    /// way is counted.
    pub fn most_for(&self, bucket: u64) -> u64 {
        let doubled = |len: usize, cap: usize, size: usize| -> u64 {
            if len + 2 > cap {
                (cap.max(4) * size) as u64
            } else {
                0
            }
        };
        let word = std::mem::size_of::<u64>();
        let reach = self.reach_for(bucket);
        let ring = self.ring_for(&reach);
        // The older lists, as each bucket that folds grows them.
        let mut older: [(usize, usize); 3] =
            std::array::from_fn(|c| (self.older.list[c].len(), self.older.list[c].capacity()));
        let mut folds = 0u64;
        for b in self.ring.iter().take(reach.folds as usize) {
            for c in CLASSES {
                let (len, cap) = older[c];
                let need = len + b.list[c].len();
                let now = grown(cap, need);
                folds += ((now - cap) * word) as u64;
                older[c] = (need, now);
            }
        }
        let lists = match (reach.front, reach.made) {
            (None, _) => CLASSES
                .map(|c| doubled(older[c].0, older[c].1, word))
                .iter()
                .sum(),
            (Some(_), true) => CLASSES.len() as u64 * doubled(0, 0, word),
            (Some(_), false) => match self.at_ref(bucket + 1) {
                Some(b) => CLASSES
                    .map(|c| doubled(b.list[c].len(), b.list[c].capacity(), word))
                    .iter()
                    .sum(),
                None => CLASSES.len() as u64 * doubled(0, 0, word),
            },
        };
        let dirty = doubled(
            self.dirty.len(),
            self.dirty.capacity(),
            std::mem::size_of::<(usize, u64)>(),
        );
        ring + folds + lists + dirty
    }

    /// **`entry` is filed at `bucket` of `class`**, freeing `bytes`.
    pub fn file(&mut self, class: usize, bucket: u64, entry: u64, bytes: u64) {
        let place = self.make(bucket);
        let Some(b) = self.at(place) else {
            return;
        };
        b.bytes[class] += bytes;
        b.live[class] += 1;
        let was = vec_bytes(&b.list[class]);
        b.list[class].push(entry);
        let now = vec_bytes(&b.list[class]);
        self.lists = self.lists - was + now;
        if self.cursor[class] > place {
            self.cursor[class] = place;
        }
    }

    /// **What was filed at `bucket` of `class`, freeing `bytes`, is not
    /// there any more**: its entry, left in the list, is read as gone.
    pub fn unfile(&mut self, class: usize, bucket: u64, bytes: u64) {
        let place = self.place(bucket);
        let Some(b) = self.at(place) else {
            return;
        };
        b.bytes[class] = b.bytes[class].saturating_sub(bytes);
        b.live[class] = b.live[class].saturating_sub(1);
        if b.list[class].len() > 2 * b.live[class] as usize + 16 {
            self.dirty.push((class, place));
        }
    }

    /// What is filed at `bucket` of `class` frees `now` where it freed
    /// `was`.
    pub fn add(&mut self, class: usize, bucket: u64, was: u64, now: u64) {
        let place = self.place(bucket);
        if let Some(b) = self.at(place) {
            b.bytes[class] = b.bytes[class].saturating_sub(was) + now;
        }
    }

    /// The age in buckets, times its class's, of what is at `place`.
    fn age(&self, class: usize, place: u64, head: u64) -> u64 {
        let age = if place == OLDER {
            WINDOW
        } else {
            head.saturating_sub(place - 1).min(WINDOW)
        };
        age * factor(class)
    }

    /// **The cutoff** that frees at least `excess`, the head at bucket
    /// `head`: walking every class from the oldest, each bucket at its
    /// age times its class's, the age at which what is that old or older
    /// first frees `excess`; 0 where everything does not. What is filed
    /// and may not go, `less` (by class, bucket and bytes), is not counted.
    pub fn cutoff(&self, excess: u64, head: u64, less: &[(usize, u64, u64)]) -> u64 {
        // Each class from its oldest: the older bucket, then the buckets
        // kept, oldest first; their ages never rise along the way.
        let count = self.ring.len() as u64 + 1;
        let place = |i: u64| if i == 0 { OLDER } else { self.front + i };
        let mut next = [0u64; 3];
        let mut freed = 0u64;
        loop {
            let mut oldest: Option<u64> = None;
            for class in CLASSES {
                if next[class] < count {
                    let age = self.age(class, place(next[class]), head);
                    oldest = Some(oldest.map_or(age, |o| o.max(age)));
                }
            }
            let Some(age) = oldest else {
                return 0;
            };
            for class in CLASSES {
                while next[class] < count && self.age(class, place(next[class]), head) == age {
                    let at = place(next[class]);
                    let bytes = self.at_ref(at).map_or(0, |b| b.bytes[class]);
                    let kept: u64 = (less.iter())
                        .filter(|&&(c, bucket, _)| c == class && self.place(bucket) == at)
                        .map(|&(.., bytes)| bytes)
                        .sum();
                    freed = freed.saturating_add(bytes.saturating_sub(kept));
                    next[class] += 1;
                }
            }
            if freed >= excess {
                return age;
            }
        }
    }

    /// Every walk starts again from the oldest.
    pub fn reset(&mut self) {
        self.cursor = [OLDER; 3];
    }

    /// **The age, times its class's, of the next bucket of `class` with an
    /// entry**, the walk moved to it; `None` past the freshest.
    pub fn peek(&mut self, class: usize, head: u64) -> Option<u64> {
        loop {
            let place = self.cursor[class];
            if place == END {
                return None;
            }
            match self.at_ref(place) {
                Some(b) if !b.list[class].is_empty() => return Some(self.age(class, place, head)),
                _ => {}
            }
            self.cursor[class] = match self.back() {
                None => END,
                Some(_) if place == OLDER || place < self.front + 1 => self.front + 1,
                Some(back) if place > back => END,
                Some(_) => place + 1,
            };
        }
    }

    /// **The last entry of the bucket the walk of `class` is at**, and that
    /// bucket's place.
    pub fn pop(&mut self, class: usize) -> Option<(u64, u64)> {
        let place = self.cursor[class];
        let b = self.at(place)?;
        let entry = b.list[class].pop()?;
        // A list emptied where nothing is filed any more is let go; one
        // whose entries were passed over keeps its room for them.
        if b.list[class].is_empty() && b.live[class] == 0 {
            let gone = std::mem::take(&mut b.list[class]);
            self.lists -= vec_bytes(&gone);
        }
        Some((place, entry))
    }

    /// **An entry popped and passed over, filed back** at its place: into
    /// the room its list kept for it, or, where its bucket went into the
    /// one of everything older meanwhile, there; the walk goes back to it.
    pub fn repush(&mut self, class: usize, place: u64, entry: u64) {
        let place = if self.at_ref(place).is_some() {
            place
        } else {
            OLDER
        };
        if let Some(b) = self.at(place) {
            let was = vec_bytes(&b.list[class]);
            b.list[class].push(entry);
            let now = vec_bytes(&b.list[class]);
            self.lists = self.lists - was + now;
        }
        if self.cursor[class] > place {
            self.cursor[class] = place;
        }
    }

    /// The lists to make short again, each once.
    pub fn take_dirty(&mut self) -> Vec<(usize, u64)> {
        let mut dirty = std::mem::take(&mut self.dirty);
        dirty.sort_unstable();
        dirty.dedup();
        dirty
    }

    /// The list of `class` at `place`, taken to be made short.
    pub fn take_list(&mut self, class: usize, place: u64) -> Option<Vec<u64>> {
        let b = self.at(place)?;
        let list = std::mem::take(&mut b.list[class]);
        self.lists -= vec_bytes(&list);
        Some(list)
    }

    /// The list of `class` at `place`, made short, given back: kept at no
    /// more than twice its length.
    pub fn give_list(&mut self, class: usize, place: u64, mut list: Vec<u64>) {
        if list.capacity() > 2 * list.len() + 16 {
            list.shrink_to(2 * list.len());
        }
        let bytes = vec_bytes(&list);
        if let Some(b) = self.at(place) {
            b.list[class] = list;
            self.lists += bytes;
        }
    }

    /// The list of what to make short, emptied, given back to be used
    /// again.
    pub fn give_dirty(&mut self, mut dirty: Vec<(usize, u64)>) {
        dirty.clear();
        if self.dirty.is_empty() && self.dirty.capacity() < dirty.capacity() {
            self.dirty = dirty;
        }
    }

    /// **How old the least fresh thing filed is**, in slots: `None` where
    /// nothing is.
    pub fn oldest(&self, head: u64) -> Option<u64> {
        if self.older.bytes.iter().any(|b| *b > 0) {
            return Some(WINDOW * BUCKET_SLOTS);
        }
        let i = self
            .ring
            .iter()
            .position(|b| b.bytes.iter().any(|b| *b > 0))?;
        Some(head.saturating_sub(self.front + i as u64) * BUCKET_SLOTS)
    }

    /// **How old the least fresh thing of `class` filed is**, in slots, by
    /// its own freshness, not as its class ages: `None` where nothing of it
    /// is.
    pub fn oldest_of(&self, class: usize, head: u64) -> Option<u64> {
        if self.older.bytes[class] > 0 {
            return Some(WINDOW * BUCKET_SLOTS);
        }
        let i = self.ring.iter().position(|b| b.bytes[class] > 0)?;
        Some(head.saturating_sub(self.front + i as u64) * BUCKET_SLOTS)
    }

    /// The buckets the ring has room for: what a test reads.
    #[cfg(test)]
    pub fn ring_room(&self) -> usize {
        self.ring.capacity()
    }

    /// Every bucket's bytes that are not 0, by class, bucket (`None`:
    /// older) and bytes: what a test holds against a recount.
    #[cfg(test)]
    pub fn view(&self) -> Vec<(usize, Option<u64>, u64)> {
        let mut out = Vec::new();
        for class in [OWN, FAR, STATE] {
            if self.older.bytes[class] > 0 {
                out.push((class, None, self.older.bytes[class]));
            }
            for (i, b) in self.ring.iter().enumerate() {
                if b.bytes[class] > 0 {
                    out.push((class, Some(self.front + i as u64), b.bytes[class]));
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// **Filing takes from the allocator no more than [`Ages::most_for`]
    /// says**, wherever the bucket is: at the head or just past it, a
    /// little behind, behind the oldest kept by up to a day, at the edge of
    /// the window or past it, after the head moved on with nothing filed,
    /// and after it jumped past the window, so that what is kept folds into
    /// the bucket of everything older. A walk of 20,000 steps, three times,
    /// reads what filing at a bucket may take, files there once or twice,
    /// and between unfiles, moves the head and trims; and every filing
    /// lands: what the buckets hold is what is filed and not unfiled, read
    /// every 64 steps, which a filing made nowhere leaves apart for good
    /// (red: the buckets kept made one by one, the ring doubling each time
    /// it filled, past what was said; and, with one bucket fewer folding
    /// than reaching the head takes, a filing at that bucket made
    /// nowhere).
    #[test]
    fn filing_takes_no_more_than_most_for_says() {
        for seed in 1..=3u64 {
            let mut d = Draw(seed);
            let mut ages = Ages::default();
            let mut head = 1_000_000u64;
            let mut filed: Vec<(usize, u64, u64)> = Vec::new();
            for step in 0..20_000u32 {
                match d.below(100) {
                    0..=9 => {
                        head += d.below(40);
                        ages.reach(head);
                    }
                    10 => {
                        head += WINDOW + d.below(100);
                        ages.reach(head);
                    }
                    11..=29 if !filed.is_empty() => {
                        let i = d.below(filed.len() as u64) as usize;
                        let (class, bucket, bytes) = filed.swap_remove(i);
                        ages.unfile(class, bucket, bytes);
                    }
                    30..=31 => ages.trim(),
                    _ => {
                        let bucket = match d.below(12) {
                            0..=4 => head - d.below(20),
                            5 => head + 1 + d.below(2),
                            6 => head - d.below(400),
                            7 | 8 => head - d.below(4_000),
                            9 => head + 1 - WINDOW - d.below(3),
                            _ => head - d.below(2 * WINDOW),
                        };
                        let (before, most) = (ages.bytes(), ages.most_for(bucket));
                        for _ in 0..1 + d.below(2) {
                            let class = d.below(3) as usize;
                            let bytes = 1 + d.below(5_000);
                            ages.file(class, bucket, u64::from(step), bytes);
                            filed.push((class, bucket, bytes));
                        }
                        let took = ages.bytes().saturating_sub(before);
                        assert!(
                            took <= most,
                            "seed {seed} step {step}: at bucket {bucket}, the head at {head}, \
                             filing took {took}, said {most}"
                        );
                    }
                }
                if step % 64 == 63 {
                    let kept: u64 = ages.view().iter().map(|(.., bytes)| bytes).sum();
                    let filed: u64 = filed.iter().map(|(.., bytes)| bytes).sum();
                    assert_eq!(kept, filed, "seed {seed} step {step}: what is filed, kept");
                }
            }
        }
    }

    /// **The ring never has room for more than twice the window**, what
    /// [`RING_MOST`] is: a ring given room for 16,000 buckets, then for
    /// 10 more than the window (the head moved on, the oldest folding),
    /// then the head a window on again, which needs one bucket short of
    /// twice the window, has room for twice the window; at each step the
    /// ring grew by what [`Ages::most_for`] said of it, to the byte, and
    /// filing took no more than it said in all (red: doubled past it, to
    /// 65,556; and, with the ring priced by the lists' rule, uncapped,
    /// said 32,778 buckets where it grew 32,758).
    #[test]
    fn the_ring_never_has_room_for_more_than_twice_the_window() {
        let bucket = std::mem::size_of::<Bucket>() as u64;
        // Files at `at`: the ring's growth in bytes held to what was said
        // of it, the whole to what was said in all.
        let file = |ages: &mut Ages, at: u64, entry: u64| {
            let said = ages.ring_for(&ages.reach_for(at));
            let (room, before, most) = (ages.ring_room(), ages.bytes(), ages.most_for(at));
            ages.file(OWN, at, entry, 100);
            assert_eq!((ages.ring_room() - room) as u64 * bucket, said, "at {at}");
            assert!(ages.bytes() - before <= most, "at {at}");
        };
        let mut ages = Ages::default();
        let mut head = 1_000_000;
        ages.reach(head);
        file(&mut ages, head, 1);
        file(&mut ages, head - 15_999, 2);
        assert_eq!(ages.ring_room(), 16_000);
        head += 16_778;
        ages.reach(head);
        file(&mut ages, head, 3);
        assert_eq!(ages.ring_room(), WINDOW as usize + 10);
        head += WINDOW - 1;
        ages.reach(head);
        file(&mut ages, head, 4);
        assert_eq!(ages.ring_room(), RING_ROOM);
        assert_eq!(RING_MOST, 2 * WINDOW * bucket);
    }
}
