//! **A tick array worked out once**: its initialized ticks in the order
//! of their places, each with its tick and the price a turn headed for it
//! walks to.
//!
//! A walk that comes to an array reads it place by place: up to
//! eighty-eight places of 113 bytes, most of them empty on most pools, to
//! find the few ticks a swap stops at; and a turn works the price of its
//! tick out of the tick, a product for each bit of it. Both are functions
//! of the array's bytes and of the pool's tick spacing alone, and a pool
//! is quoted many times on the same bytes. So a pool opened works them
//! out for the arrays its walks come to, those whose addresses it keeps
//! and whose accounts it is handed as the program's ([`crate::Whirlpool`]),
//! and a walk that comes to one of them reads what was worked out instead
//! of the bytes: where the account it is handed there is that one, the
//! same bytes in the same place in memory, which what was worked out
//! keeps alive, under the program. Any other account is read from its
//! bytes as it always is. A pool opened again keeps what was worked out of
//! each array whose account is still the one it was worked out from.
//!
//! What a walk reads here is what it reads of the bytes, in the same
//! order: every place that holds an initialized tick, and every place
//! that does not read, at which the walk stops with the same refusal;
//! the places in between are the ones a walk passes without a turn. The
//! swap's arithmetic does not change: a turn is given the price it would
//! work out itself ([`crate::tick::sqrt_price_at_tick`]).

use std::sync::Arc;

use dad_venue::{Account, Address, Refusal};

use crate::accounts::TickArray;
use crate::price::Swap;
use crate::program::PROGRAM;
use crate::tick::{self, sqrt_price_at_tick, TICKS_PER_ARRAY};

/// What a place of an array holds, for a walk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// An initialized tick, with the price of its tick.
    Tick,
    /// An initialized tick past the end of the scale: a turn headed for
    /// it is refused.
    OffScale,
    /// Bytes that do not read as a tick: a walk that comes to the place
    /// refuses the array.
    Unread,
}

/// One place a walk stops at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Placed {
    pub(crate) sqrt: u128,
    pub(crate) net: i128,
    pub(crate) tick: i32,
    pub(crate) place: u8,
    pub(crate) holds: Holds,
}

/// **One state of one tick array, worked out.**
#[derive(Debug)]
pub(crate) struct Prepared {
    /// The bytes it was worked out from. An account is this one where its
    /// bytes are these, at the same place: kept alive here, that place
    /// holds no other bytes while this lives.
    data: Arc<[u8]>,
    /// The array's index and the pool's tick spacing: its first tick and
    /// its ticks are worked out from them.
    index: i32,
    spacing: u16,
    /// Each place that holds an initialized tick, or does not read, from
    /// the lowest.
    places: Box<[Placed]>,
}

/// A walk comes to an account that is not the pool's array.
const NOT_AN_ARRAY: Refusal = Refusal::Degenerate("not the pool's tick array");

impl Prepared {
    /// **The array of index `index` of the pool at `pool`**, of a tick
    /// spacing of `spacing`, from its account's bytes. `None` where the
    /// bytes are not that array, which a walk refuses from the bytes, or a
    /// tick of it is not an i32.
    pub(crate) fn of(
        pool: &Address,
        index: i32,
        spacing: u16,
        data: &Arc<[u8]>,
    ) -> Option<Prepared> {
        let start_tick = index.checked_mul(tick::array_span(spacing))?;
        let array = TickArray::decode(data)
            .filter(|array| array.whirlpool == *pool && array.start_tick == start_tick)?;
        let places = 0..TICKS_PER_ARRAY as usize;
        let count = places
            .clone()
            .filter(|place| !matches!(array.tick(*place), Some(None)))
            .count();
        let mut held = Vec::with_capacity(count);
        for place in places {
            let (net, holds) = match array.tick(place) {
                Some(None) => continue,
                Some(Some(net)) => (net, Holds::Tick),
                None => (0, Holds::Unread),
            };
            // The tick a walk crosses at this place: a place is under 88.
            let tick = i32::try_from(place)
                .ok()?
                .checked_mul(i32::from(spacing))?
                .checked_add(start_tick)?;
            let (sqrt, holds) = match (holds, sqrt_price_at_tick(tick)) {
                (Holds::Tick, Some(sqrt)) => (sqrt, Holds::Tick),
                (Holds::Tick, None) => (0, Holds::OffScale),
                (other, _) => (0, other),
            };
            held.push(Placed {
                sqrt,
                net,
                tick,
                place: u8::try_from(place).ok()?,
                holds,
            });
        }
        Some(Prepared {
            data: Arc::clone(data),
            index,
            spacing,
            places: held.into_boxed_slice(),
        })
    }

    /// Whether `account` is the account this was worked out from, as the
    /// array of index `index` of a pool of a tick spacing of `spacing`:
    /// the program's, with the same bytes at the same place.
    pub(crate) fn is(&self, index: i32, spacing: u16, account: &Account) -> bool {
        self.index == index
            && self.spacing == spacing
            && account.owner == PROGRAM
            && Arc::ptr_eq(&self.data, &account.data)
    }

    /// The bytes this keeps beside the account's own: itself, its
    /// reference counts, and its places.
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Prepared>()
            + 2 * std::mem::size_of::<usize>()
            + std::mem::size_of_val::<[Placed]>(&self.places)
    }

    /// **The places a walk stops at of `from` and the `count` after it in
    /// the swap's order** (down where `a_to_b`), in that order.
    pub(crate) fn stops(
        &self,
        a_to_b: bool,
        (from, count): (usize, usize),
    ) -> impl Iterator<Item = &Placed> {
        let (low, high) = if a_to_b {
            ((from + 1).saturating_sub(count), from)
        } else {
            (from, (from + count).saturating_sub(1))
        };
        // Ascending by place: those within are one run of them.
        let first = self.places.partition_point(|p| usize::from(p.place) < low);
        let past = self
            .places
            .partition_point(|p| usize::from(p.place) <= high);
        let within = if count == 0 {
            &[][..]
        } else {
            self.places.get(first..past).unwrap_or_default()
        };
        let last = within.len().wrapping_sub(1);
        (0..within.len()).filter_map(move |at| within.get(if a_to_b { last - at } else { at }))
    }

    /// **Walks `swap` across the array's places `from` and the `count`
    /// after it in the swap's order** (down where `a_to_b`), until it is
    /// done: across each initialized tick, with the price worked out; a
    /// place that does not read refuses the array where the walk comes to
    /// it. The first `skip` ticks are crossed already, and are counted out
    /// of it.
    pub(crate) fn walk(
        &self,
        swap: &mut Swap,
        a_to_b: bool,
        places: (usize, usize),
        skip: &mut u16,
    ) -> Result<(), Refusal> {
        for placed in self.stops(a_to_b, places) {
            if *skip > 0 {
                *skip -= 1;
                continue;
            }
            if swap.done() {
                break;
            }
            let sqrt = match placed.holds {
                Holds::Tick => Some(placed.sqrt),
                Holds::OffScale => None,
                Holds::Unread => return Err(NOT_AN_ARRAY),
            };
            swap.cross_at(placed.tick, Some(placed.net), sqrt)?;
        }
        Ok(())
    }

    /// The places worked out, from the lowest: for a test to read.
    #[cfg(test)]
    pub(crate) fn places_of(&self) -> &[Placed] {
        &self.places
    }

    /// The same, for a test to spoil.
    #[cfg(test)]
    pub(crate) fn places_mut(&mut self) -> &mut [Placed] {
        &mut self.places
    }
}

/// **The arrays a pool worked out**, by index.
#[derive(Debug, Clone, Default)]
pub(crate) struct Arrays(Vec<Arc<Prepared>>);

impl Arrays {
    /// Keeps `array`, with room for `most` taken when the first comes: a
    /// pool that works none out keeps nothing.
    pub(crate) fn push(&mut self, array: Arc<Prepared>, most: usize) {
        if self.0.capacity() == 0 {
            self.0.reserve_exact(most);
        }
        self.0.push(array);
    }

    /// Whether an array of index `index` is kept.
    pub(crate) fn has(&self, index: i32) -> bool {
        self.0.iter().any(|p| p.index == index)
    }

    /// What was worked out of `account` as the array of index `index` of
    /// a pool of a tick spacing of `spacing`, where it was.
    pub(crate) fn of(&self, index: i32, spacing: u16, account: &Account) -> Option<&Prepared> {
        self.0
            .iter()
            .find(|p| p.index == index)
            .map(|p| &**p)
            .filter(|p| p.is(index, spacing, account))
    }

    /// The one of these worked out of `account` as that array, to be kept.
    pub(crate) fn kept(
        &self,
        index: i32,
        spacing: u16,
        account: &Account,
    ) -> Option<Arc<Prepared>> {
        self.0
            .iter()
            .find(|p| p.is(index, spacing, account))
            .cloned()
    }

    /// How many arrays were worked out.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// The bytes they keep beside their accounts', the list's room
    /// included.
    pub(crate) fn bytes(&self) -> usize {
        self.0.capacity() * std::mem::size_of::<Arc<Prepared>>()
            + self.0.iter().map(|p| p.bytes()).sum::<usize>()
    }

    /// The one worked out as the array of index `index`, for a test.
    #[cfg(test)]
    pub(crate) fn arc(&self, index: i32) -> Option<Arc<Prepared>> {
        self.0.iter().find(|p| p.index == index).cloned()
    }

    #[cfg(test)]
    pub(crate) fn get_mut(&mut self, index: i32) -> Option<&mut Prepared> {
        self.0
            .iter_mut()
            .find(|p| p.index == index)
            .and_then(Arc::get_mut)
    }
}

#[cfg(test)]
pub(crate) mod tests;
