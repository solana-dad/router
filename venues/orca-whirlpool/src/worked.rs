//! **What a pool's quotes read, worked out once** for a state whose
//! accounts stand ([`dad_venue::Pool::work_out`]): its oracle, what each
//! mint withholds, the tick arrays of a walk either way, and its first
//! turns laid flat ([`crate::laid`]).
//!
//! An array the pool worked out ([`crate::prepared`]) is walked from that;
//! any other, as it is held: the walk reads it from the account kept here.

use std::sync::Arc;

use dad_token::fee::TransferFeeConfig;
use dad_venue::{Address, Refusal};

use crate::accounts::Oracle;
use crate::laid::Ways;
use crate::pool::ArrayOf;
use crate::prepared::Prepared;

/// One array of a walk.
#[derive(Debug, Clone)]
pub(crate) enum Found {
    /// No account at its address: no tick initialized.
    Empty,
    /// Worked out.
    Prepared(Arc<Prepared>),
    /// An account nothing was worked out of.
    Held(Box<ArrayOf>),
}

/// **The arrays of a walk one way**, each with its first tick.
#[derive(Debug, Clone)]
pub(crate) struct Way {
    /// What a walk is refused for before its first array.
    pub(crate) refused: Option<Refusal>,
    pub(crate) arrays: Box<[(i32, Found)]>,
    /// How a walk that goes past them ends: at an array not held, at none,
    /// or refused.
    pub(crate) end: Result<Option<Address>, Refusal>,
}

/// What each mint withholds, token A's first, as each is refused.
pub(crate) type MintFees = [Result<Option<TransferFeeConfig>, Refusal>; 2];

/// **What a pool's quotes read.**
#[derive(Debug, Clone)]
pub(crate) struct Read {
    /// The first turns of its walks, laid flat.
    pub(crate) laid: Ways,
    pub(crate) oracle: Result<Option<Box<Oracle>>, Refusal>,
    /// Where a mint is under Token-2022.
    pub(crate) fees: Option<Box<MintFees>>,
    /// The walk of a swap that gives token A, then of one that takes it.
    pub(crate) ways: [Way; 2],
}

impl Read {
    /// What it keeps past its own size, the arrays worked out aside.
    pub(crate) fn bytes(&self) -> usize {
        let arrays = self.ways.iter().flat_map(|way| way.arrays.iter());
        let walks: usize = arrays
            .map(|array| {
                std::mem::size_of_val(array)
                    + match &array.1 {
                        Found::Held(held) => std::mem::size_of_val(&**held),
                        Found::Empty | Found::Prepared(_) => 0,
                    }
            })
            .sum();
        let oracle = match &self.oracle {
            Ok(Some(oracle)) => std::mem::size_of_val(&**oracle),
            Ok(None) | Err(_) => 0,
        };
        let fees = self.fees.as_deref().map_or(0, std::mem::size_of_val);
        walks + oracle + fees + self.laid.bytes()
    }
}
