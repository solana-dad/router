//! **A tick array worked out once**: its initialized ticks in the order
//! of their places, each with the price a turn headed for it walks to.
//!
//! A walk that comes to an array reads it place by place: sixty places of
//! 168 bytes, most of them empty on most pools, to find the few ticks a
//! swap stops at; and a turn works the price of its tick out of the
//! tick's index, a product for each bit of it. Both are functions of the
//! array's bytes alone, and a pool is quoted many times on the same
//! bytes. So a pool opened works them out for the arrays its walks come
//! to first, those whose addresses it keeps and whose accounts it is
//! handed as the program's ([`crate::Clmm`]), and a walk that comes to
//! one of them reads what was worked out instead of the bytes: where the
//! account it is handed there is that one, the same bytes in the same
//! place in memory, which what was worked out keeps alive, under the
//! program. Any other account is read from its bytes as it always is. A
//! pool opened again keeps what was worked out of each array whose
//! account is still the one it was worked out from.
//!
//! What a walk reads here is what it reads of the bytes, in the same
//! order: every place that holds an initialized tick, and every place
//! whose limit orders do not fit a u64, at which the walk stops with the
//! same refusal; the places in between are the ones a walk passes without
//! a turn. The swap's arithmetic does not change: a turn is given the
//! price it would work out itself ([`crate::price::sqrt_of`]).

use std::sync::Arc;

use dad_venue::{Account, Address, Refusal};

use crate::accounts::{Tick, TICKS_PER_ARRAY};
use crate::price::sqrt_of;
use crate::Concentrated;

/// A walk comes to a tick whose limit orders do not fit a u64.
pub(crate) const ORDERS_PAST_A_U64: Refusal =
    Refusal::Degenerate("a tick's limit orders do not fit a u64");

/// One place a walk stops at: its tick as the bytes hold it, and the price
/// a turn headed for it walks to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Ticked {
    pub(crate) tick: Tick,
    pub(crate) sqrt: u128,
}

/// **One state of one tick array, worked out.**
#[derive(Debug)]
pub(crate) struct Prepared {
    /// The bytes it was worked out from. An account is this one where its
    /// bytes are these, at the same place: kept alive here, that place
    /// holds no other bytes while this lives.
    data: Arc<[u8]>,
    /// The array's index and the ticks an array of the pool spans: its
    /// first tick is their product.
    index: i32,
    span: i32,
    /// Each place that holds an initialized tick, or orders that do not
    /// fit a u64, from the lowest.
    ticks: Box<[Ticked]>,
}

impl Prepared {
    /// **The array of index `index` of the pool at `pool`**, its arrays
    /// `span` ticks each, from its account's bytes, read as `module`'s
    /// program lays them out. `None` where the bytes are not that array,
    /// which a walk refuses from the bytes.
    pub(crate) fn of(
        module: &Concentrated,
        pool: &Address,
        index: i32,
        span: i32,
        data: &Arc<[u8]>,
    ) -> Option<Prepared> {
        let start_tick = index.checked_mul(span)?;
        let array = module
            .tick_array(data)
            .filter(|array| array.pool == *pool && array.start_tick == start_tick)?;
        let places = 0..TICKS_PER_ARRAY as usize;
        let mut count = 0;
        for i in places.clone() {
            count += usize::from(array.tick(i)?.is_initialized());
        }
        let mut ticks = Vec::with_capacity(count);
        for i in places {
            let tick = array.tick(i)?;
            if tick.is_initialized() {
                ticks.push(Ticked {
                    tick,
                    sqrt: sqrt_of(&tick)?,
                });
            }
        }
        Some(Prepared {
            data: Arc::clone(data),
            index,
            span,
            ticks: ticks.into_boxed_slice(),
        })
    }

    /// Whether `account` is the account this was worked out from, as the
    /// array of index `index` at a span of `span`: `program`'s, with
    /// the same bytes at the same place.
    pub(crate) fn is(&self, program: &Address, index: i32, span: i32, account: &Account) -> bool {
        self.index == index
            && self.span == span
            && account.owner == *program
            && Arc::ptr_eq(&self.data, &account.data)
    }

    /// The bytes this keeps beside the account's own: itself, its
    /// reference counts, and its ticks.
    pub(crate) fn bytes(&self) -> usize {
        std::mem::size_of::<Prepared>()
            + 2 * std::mem::size_of::<usize>()
            + std::mem::size_of_val::<[Ticked]>(&self.ticks)
    }

    /// **The array's initialized ticks ahead of `tick_current`, handed to
    /// `turn` in the order the program finds them**, with the price a
    /// turn headed for each walks to: down from the last place, up from
    /// the first; a tick at or behind the price passed. A place whose
    /// orders do not fit a u64 stops the walk with the refusal it is.
    /// `turn` answers whether the walk goes on, and so does this.
    pub(crate) fn each(
        &self,
        zero_for_one: bool,
        tick_current: i32,
        mut turn: impl FnMut(&Tick, u128) -> Result<bool, Refusal>,
    ) -> Result<bool, Refusal> {
        let mut one = |t: &Ticked| {
            if t.tick.unfilled_orders.is_none() {
                return Err(ORDERS_PAST_A_U64);
            }
            if (zero_for_one && t.tick.tick > tick_current)
                || (!zero_for_one && t.tick.tick <= tick_current)
            {
                return Ok(true);
            }
            turn(&t.tick, t.sqrt)
        };
        if zero_for_one {
            for t in self.ticks.iter().rev() {
                if !one(t)? {
                    return Ok(false);
                }
            }
        } else {
            for t in self.ticks.iter() {
                if !one(t)? {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }

    /// The places worked out, from the lowest: for a test to read, and to
    /// spoil.
    #[cfg(test)]
    pub(crate) fn ticks_mut(&mut self) -> &mut [Ticked] {
        &mut self.ticks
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

    /// What was worked out of `account` as the array of index `index` at
    /// a span of `span`, where it was.
    pub(crate) fn of(
        &self,
        program: &Address,
        index: i32,
        span: i32,
        account: &Account,
    ) -> Option<&Prepared> {
        self.0
            .iter()
            .find(|p| p.index == index)
            .map(|p| &**p)
            .filter(|p| p.is(program, index, span, account))
    }

    /// The one of these worked out of `account` as that array, to be kept.
    pub(crate) fn kept(
        &self,
        program: &Address,
        index: i32,
        span: i32,
        account: &Account,
    ) -> Option<Arc<Prepared>> {
        self.0
            .iter()
            .find(|p| p.is(program, index, span, account))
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
