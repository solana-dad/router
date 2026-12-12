//! **The first turns of a pool's walks, laid flat** ([`dad_num::laid`])
//! when its accounts stand: what a quote reads before anything else, and
//! mostly all it reads.
//!
//! A walk is laid for each way and, under an adaptive fee, for each of the
//! three things a clock does to the oracle's references
//! ([`Regime`]): within one, every turn's rate, range and liquidity is
//! the state's. It is laid by the loop itself ([`Swap::lay`]), up to
//! [`dad_num::laid::FAR`] turns, while a turn can be crossed whole and
//! the array it is in was worked out; where the walk comes to its end
//! within them, an amount past its last turn is refused by its sum. A
//! quote that ends in a turn not laid, or that the laid turns do not
//! answer, walks on from the last turn it crossed whole, in the loop.

use std::sync::Arc;

use dad_num::laid::{Builder, FeeOn, Layer, Line, Paths, Prices, Walk, LANES};

use crate::accounts::AdaptiveFee;
use crate::price::{Moves, Regime, Swap, REGIMES};
use crate::tick::sqrt_price_at_tick;

/// A fee comes on top of what a swap gives.
pub(crate) const FEE_ON: FeeOn = FeeOn::Input;

const _: () = assert!(REGIMES.len() == LANES);

/// **A pool's walks, laid.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ways {
    /// The clock from which a quote reads them: before it, a swap is
    /// refused for the clock.
    from: u64,
    /// When the oracle's references move, under an adaptive fee.
    moves: Option<Moves>,
    paths: Paths,
    /// None where nothing is laid.
    lines: Option<Arc<[Line]>>,
}

impl Ways {
    /// None laid, of a pool whose swaps the clock refuses before `from`,
    /// its oracle's fee `fee`.
    pub(crate) fn none(from: u64, fee: Option<&AdaptiveFee>) -> Ways {
        Ways {
            from,
            moves: fee.map(Moves::of),
            paths: Paths::default(),
            lines: None,
        }
    }

    /// The same, with what `builder` laid.
    pub(crate) fn with(self, builder: &Builder) -> Ways {
        let (paths, lines) = builder.done();
        let lines = match lines {
            [] => None,
            lines => Some(Arc::from(lines)),
        };
        Ways {
            paths,
            lines,
            ..self
        }
    }

    /// The walk of one way for a swap at `now`, where it is laid.
    #[inline]
    pub(crate) fn at(&self, a_to_b: bool, now: i64) -> Option<Walk<'_>> {
        let now = u64::try_from(now).ok().filter(|now| *now >= self.from)?;
        let regime = match &self.moves {
            Some(moves) => moves.at(now)?,
            None => Regime::Held,
        };
        self.walk(a_to_b, regime)
    }

    /// The walk of one way under `regime`, where it is laid.
    #[inline]
    pub(crate) fn walk(&self, a_to_b: bool, regime: Regime) -> Option<Walk<'_>> {
        self.paths.walk(self.lines(), a_to_b, regime as usize)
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

/// **Lays the turns of `swap` up to `tick` and across it**: whether all
/// were laid.
pub(crate) fn stop(
    swap: &mut Swap,
    layer: &mut Layer<'_>,
    edges: &mut Prices,
    (tick, net, sqrt_tick): (i32, Option<i128>, Option<u128>),
) -> bool {
    let mut price = |tick: i32| edges.of(tick, sqrt_price_at_tick);
    let mut whole = |crossed: &_| layer.cross(crossed);
    let crossed = swap.lay(tick, net, sqrt_tick, &mut price, &mut whole);
    if crossed {
        layer.stop();
    }
    crossed
}

#[cfg(test)]
mod tests;
