//! **The first turns of a pool's walks, laid flat** ([`dad_num::laid`])
//! when its accounts stand: what a quote reads before anything else, and
//! mostly all it reads.
//!
//! A walk is laid for each way and, under a dynamic fee, for each of the
//! three things a clock does to the references ([`Regime`]): within one,
//! every turn's rate, range and liquidity is the state's. It is laid by
//! the loop itself ([`Swap::lay`]), up to [`dad_num::laid::FAR`] turns,
//! while a turn can be crossed whole, the array it is in was worked out
//! and the tick it comes to has no orders; where the walk comes to its end
//! within them, an amount past its last turn is refused by its sum. A
//! quote that ends in a turn not laid, or that the laid turns do not
//! answer, walks on from the last turn it crossed whole, in the loop.

use std::sync::Arc;

use dad_num::laid::{Builder, FeeOn, Layer, Line, Paths, Prices, Walk, LANES};

use crate::accounts::{DynamicFee, Tick};
use crate::price::{Moves, Regime, Swap, REGIMES};
use crate::tick::sqrt_price_at_tick;

const _: () = assert!(REGIMES.len() == LANES);

/// **A pool's walks, laid.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ways {
    /// When the references move, under a dynamic fee.
    moves: Option<Moves>,
    paths: Paths,
    /// None where nothing is laid.
    lines: Option<Arc<[Line]>>,
}

impl Ways {
    /// None laid.
    pub(crate) fn none() -> Ways {
        Ways {
            moves: None,
            paths: Paths::default(),
            lines: None,
        }
    }

    /// What `lay` lays of a pool whose dynamic fee is `fee`.
    pub(crate) fn laid(
        fee_on: [FeeOn; 2],
        fee: Option<&DynamicFee>,
        lay: impl FnOnce(&mut Builder),
    ) -> Ways {
        let mut builder = Builder::new(fee_on);
        lay(&mut builder);
        let (paths, lines) = builder.done();
        Ways {
            moves: fee.map(Moves::of),
            paths,
            lines: match lines {
                [] => None,
                lines => Some(Arc::from(lines)),
            },
        }
    }

    /// The walk of one way for a swap at `now`, where it is laid.
    #[inline]
    pub(crate) fn at(&self, zero_for_one: bool, now: u64) -> Option<Walk<'_>> {
        let regime = match &self.moves {
            Some(moves) => moves.at(now),
            None => Regime::Held,
        };
        self.walk(zero_for_one, regime)
    }

    /// The walk of one way under `regime`, where it is laid.
    #[inline]
    pub(crate) fn walk(&self, zero_for_one: bool, regime: Regime) -> Option<Walk<'_>> {
        self.paths.walk(self.lines(), zero_for_one, regime as usize)
    }

    /// A word of each line a swap reads first.
    #[inline]
    pub(crate) fn touch(&self, way: bool, amount: u64) -> u64 {
        let moves = u64::from(self.moves.is_some());
        moves ^ self.paths.touch(self.lines(), way, amount)
    }

    /// Its lines.
    fn lines(&self) -> &[Line] {
        self.lines.as_deref().unwrap_or_default()
    }

    /// The bytes it keeps past its own size: its lines, at the start of
    /// one, after their reference counts.
    pub(crate) fn bytes(&self) -> usize {
        let of = |lines: &Arc<[Line]>| (lines.len() + 1) * std::mem::size_of::<Line>();
        self.lines.as_ref().map_or(0, of)
    }
}

/// Where a fee comes from.
pub(crate) fn fee_on(input: bool) -> FeeOn {
    if input {
        FeeOn::Input
    } else {
        FeeOn::Output
    }
}

/// **Lays the turns of `swap` up to the tick `t`, at the price `sqrt`, and
/// across it**: whether all were laid.
pub(crate) fn stop(
    swap: &mut Swap,
    layer: &mut Layer<'_>,
    edges: &mut Prices,
    (t, sqrt): (&Tick, u128),
) -> bool {
    let mut price = |tick: i32| edges.of(tick, sqrt_price_at_tick);
    let mut whole = |crossed: &_| layer.cross(crossed);
    let crossed = swap.lay(t, sqrt, &mut price, &mut whole);
    if crossed {
        layer.stop();
    }
    crossed
}

#[cfg(test)]
mod tests;
