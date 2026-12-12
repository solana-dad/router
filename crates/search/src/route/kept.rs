//! **What an ask keeps, found by a key** ([`Kept`]): its prices, the lists
//! of pools it read, the legs it priced. The values lie in a list, in the
//! order they were kept, and beside it a table of places, each the number
//! of one value of the list, found by a mix of the key's own numbers. The
//! table is four bytes a place, so a value is found, and one more kept, in
//! memory the ask already read, where a table of whole values is as many
//! cache lines apart as it has values. Nothing reads the table's order,
//! and it has no seed: the same keys find the same places.

/// **A key's numbers mixed into one**, every bit of each moving every bit
/// of the answer's upper half. No seed: the same key mixes the same in
/// every process.
pub(super) trait Mixed: Copy {
    fn mixed(&self) -> u64;
}

/// Two rounds of a multiply and a fold (the finalizer of SplitMix64), the
/// second number in the second.
pub(super) const fn mix(first: u64, second: u64) -> u64 {
    const fn round(x: u64) -> u64 {
        let x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        x ^ (x >> 31)
    }
    round(round(first).wrapping_add(second))
}

/// The fewest places of a table: a power of two.
const PLACES_MIN: usize = 64;

/// The fewest values a list grows by.
const LIST_STEP: usize = 8;

/// Room for one more value in a list that is full: a quarter of what it
/// holds, [`LIST_STEP`] at least.
pub(super) fn grow_by_a_quarter<T>(list: &mut Vec<T>) {
    if list.len() == list.capacity() {
        list.reserve_exact((list.len() / 4).max(LIST_STEP));
    }
}

/// A place of a table with no value in it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Free(usize);

/// **The values of one ask, each kept by its key**: a list of them in the
/// order they were kept, and a table of places that finds one by its key
/// ([`Mixed`]), the next place on where a place is taken. The table
/// has at least twice as many places as the list has values, a power of
/// two of them; the list grows by a quarter of what it holds
/// ([`LIST_STEP`] values at least), so that what the largest ask left in
/// it is no more than a quarter over what that ask kept. Cleared for
/// each ask, never freed: once both have grown, keeping a value
/// allocates nothing.
#[derive(Debug)]
pub(super) struct Kept<K, V> {
    /// Each place: the number of a value of `list`, from one; nothing: 0.
    pub(super) places: Vec<u32>,
    pub(super) list: Vec<(K, V)>,
}

impl<K, V> Default for Kept<K, V> {
    fn default() -> Kept<K, V> {
        Kept {
            places: Vec::new(),
            list: Vec::new(),
        }
    }
}

impl<K: Mixed + PartialEq, V> Kept<K, V> {
    pub(super) fn clear(&mut self) {
        if !self.list.is_empty() {
            self.list.clear();
            self.places.fill(0);
        }
    }

    /// The bytes the list and the table hold, at their capacities.
    pub(super) fn held(&self) -> usize {
        self.places.capacity() * size_of::<u32>() + self.list.capacity() * size_of::<(K, V)>()
    }

    /// The place a key is looked for first, in a table of `places`.
    pub(super) fn first(key: &K, places: usize) -> usize {
        // The upper bits, which the mix moved most.
        (key.mixed() >> 32) as usize & (places - 1)
    }

    /// The value kept by `key`.
    pub(super) fn get(&self, key: &K) -> Option<&V> {
        self.look(key).ok()
    }

    /// The value kept by `key`, or the place one kept by it would be put
    /// ([`Kept::put`]).
    #[inline]
    pub(super) fn look(&self, key: &K) -> Result<&V, Free> {
        if self.places.is_empty() {
            return Err(Free(0));
        }
        let mask = self.places.len() - 1;
        let mut at = Self::first(key, self.places.len());
        loop {
            // A table is never full: an empty place ends every look.
            let number = self.places[at] as usize;
            if number == 0 {
                return Err(Free(at));
            }
            let (kept, value) = &self.list[number - 1];
            if kept == key {
                return Ok(value);
            }
            at = (at + 1) & mask;
        }
    }

    /// **Keeps `value` by `key`**, kept by no value, at the place it was
    /// looked for and nothing was put since ([`Kept::look`]).
    #[inline]
    pub(super) fn put(&mut self, at: Free, key: K, value: V) {
        if (self.list.len() + 1) * 2 > self.places.len() {
            return self.insert(key, value);
        }
        grow_by_a_quarter(&mut self.list);
        self.list.push((key, value));
        self.places[at.0] = self.list.len() as u32;
    }

    /// **Keeps `value` by `key`**, in the place of the value the key kept
    /// before where it kept one.
    pub(super) fn insert(&mut self, key: K, value: V) {
        if (self.list.len() + 1) * 2 > self.places.len() {
            self.grow();
        }
        let mask = self.places.len() - 1;
        let mut at = Self::first(&key, self.places.len());
        loop {
            match self.places[at] as usize {
                0 => {
                    grow_by_a_quarter(&mut self.list);
                    self.list.push((key, value));
                    self.places[at] = self.list.len() as u32;
                    return;
                }
                number if self.list[number - 1].0 == key => {
                    self.list[number - 1].1 = value;
                    return;
                }
                _ => at = (at + 1) & mask,
            }
        }
    }

    /// Twice the places, each value of the list found its place again.
    fn grow(&mut self) {
        let places = (self.places.len() * 2).max(PLACES_MIN);
        self.places.clear();
        self.places.resize(places, 0);
        let mask = places - 1;
        for (number, (key, _)) in self.list.iter().enumerate() {
            let mut at = Self::first(key, places);
            while self.places[at] != 0 {
                at = (at + 1) & mask;
            }
            self.places[at] = number as u32 + 1;
        }
    }
}
