//! **What a pool's quotes read, worked out once** for a state whose
//! accounts stand ([`dad_venue::Pool::work_out`]): whether its mints move
//! whole, its config's rate, and the tick arrays of a walk either way, in
//! the order the bitmaps name them, as far as a leg names them, with its
//! first turns laid flat ([`crate::laid`]).
//!
//! An array the pool worked out ([`crate::prepared`]) is walked from that;
//! any other, as it is held: the walk reads it from the account kept here.

use std::sync::Arc;

use dad_venue::{Refusal, Walk};

use crate::laid::Ways;
use crate::pool::Fees;
use crate::pool::{ArrayOf, ARRAYS_MOST};
use crate::prepared::Prepared;

/// One array of a walk.
#[derive(Debug, Clone)]
pub(crate) enum Found {
    /// Worked out.
    Prepared(Arc<Prepared>),
    /// As it is held: one not held or not on chain, with which the arrays
    /// kept end, or bytes nothing was worked out of.
    Held(Box<ArrayOf>),
}

/// **The arrays of a walk one way.**
#[derive(Debug, Clone)]
pub(crate) struct Way {
    /// What a walk is refused for before its first array.
    pub(crate) refused: Option<Refusal>,
    pub(crate) arrays: Box<[Found]>,
    /// How a walk that goes past them ends: `Ok(None)` where they are all,
    /// with what is missing, or refused.
    pub(crate) end: Result<Option<Refusal>, Refusal>,
}

impl Way {
    /// The arrays a walk may go to under `walk`.
    pub(crate) fn under(&self, walk: Walk) -> &[Found] {
        let most = usize::from(walk.0).min(ARRAYS_MOST);
        self.arrays.get(..most).unwrap_or(&self.arrays)
    }

    /// Whether `walk` lets a leg name no array past those kept.
    pub(crate) fn spent(&self, walk: Walk) -> bool {
        self.arrays.len() >= usize::from(walk.0).min(ARRAYS_MOST)
    }
}

/// **What a pool's quotes read.**
#[derive(Debug, Clone)]
pub(crate) struct Read {
    /// The first turns of its walks, laid flat.
    pub(crate) laid: Ways,
    /// What each of its mints withholds on a transfer, token 0's then
    /// token 1's, where they move.
    pub(crate) mints: Result<Fees, Refusal>,
    /// The trade fee of its config.
    pub(crate) trade_fee_rate: Result<u32, Refusal>,
    /// The walk of a swap that gives token 0, then of one that takes it.
    pub(crate) ways: [Way; 2],
}

impl Read {
    /// What it keeps past its own size, the arrays worked out aside: the
    /// two lists, and the arrays as they are held.
    pub(crate) fn bytes(&self) -> usize {
        self.ways
            .iter()
            .flat_map(|way| way.arrays.iter())
            .map(|found| {
                std::mem::size_of::<Found>()
                    + match found {
                        Found::Prepared(_) => 0,
                        Found::Held(array) => std::mem::size_of_val(&**array),
                    }
            })
            .sum::<usize>()
            + self.laid.bytes()
    }
}
