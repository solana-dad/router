//! **What a pair's quotes read, worked out once** for a state whose
//! accounts stand ([`dad_venue::Pool::work_out`]): what each mint withholds,
//! and the two walks from the active bin, each the arrays the program goes
//! to in their order with the bins of each that hold something, and laid
//! flat ([`crate::laid`]).
//!
//! A walk over it ([`Read::walk`]) is the walk over the accounts
//! (`Dlmm::walk`) with the bins that hold nothing left out: a bin with
//! nothing to sell changes nothing of a swap. Which arrays a walk goes to,
//! and where it ends, depends on the pair, the bitmap extension and the
//! arrays, and on nothing of the swap but its way.
//!
//! The bins of an array are kept by the array's own allocation: the pair
//! opened again carries those whose account is the same one ([`Arrays`]).

use std::sync::Arc;

use dad_token::fee::TransferFeeConfig;
use dad_venue::{Refusal, Walk};

use crate::accounts::{bins_of, Bin, BinArray};
use crate::laid::Ways;
use crate::pool::ARRAYS_MOST;

/// Place of a bin with no orders ([`Held::orders`]).
const NO_ORDERS: u32 = u32::MAX;

/// A bin that holds something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    /// The price, low half first: eight bytes of alignment, not sixteen.
    price: [u64; 2],
    amount_x: u64,
    amount_y: u64,
    id: i32,
    /// The place of its orders, where it has any.
    orders: u32,
}

/// The limit orders of a bin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Orders {
    open: u64,
    processed: u64,
    ask_side: bool,
}

/// **The bins of one array that hold something**, the lowest first.
#[derive(Debug, Clone)]
pub(crate) struct Bins {
    bins: Arc<[Held]>,
    /// Their orders: pairs with none keep nothing.
    orders: Option<Arc<[Orders]>>,
}

impl Bins {
    /// Those of `array`.
    pub(crate) fn of(array: &BinArray<'_>) -> Bins {
        let ids = i32::try_from(array.index)
            .ok()
            .and_then(bins_of)
            .map_or(0..0, |(lowest, highest)| lowest..highest.saturating_add(1));
        let mut bins = Vec::new();
        let mut orders = Vec::new();
        for id in ids {
            let Some(bin) = array.bin(id) else {
                continue;
            };
            let ordered = bin.open_orders | bin.processed_orders != 0;
            if bin.amount_x | bin.amount_y == 0 && !ordered {
                continue;
            }
            bins.push(Held {
                price: [bin.price as u64, (bin.price >> 64) as u64],
                amount_x: bin.amount_x,
                amount_y: bin.amount_y,
                id,
                orders: if ordered {
                    orders.len() as u32
                } else {
                    NO_ORDERS
                },
            });
            if ordered {
                orders.push(Orders {
                    open: bin.open_orders,
                    processed: bin.processed_orders,
                    ask_side: bin.ask_side,
                });
            }
        }
        Bins {
            bins: bins.into(),
            orders: (!orders.is_empty()).then(|| orders.into()),
        }
    }

    /// The bin `held` is of its array.
    fn bin(&self, held: &Held) -> Bin {
        let orders = self
            .orders
            .as_deref()
            .and_then(|orders| orders.get(held.orders as usize));
        Bin {
            amount_x: held.amount_x,
            amount_y: held.amount_y,
            price: u128::from(held.price[0]) | u128::from(held.price[1]) << 64,
            open_orders: orders.map_or(0, |o| o.open),
            processed_orders: orders.map_or(0, |o| o.processed),
            ask_side: orders.is_some_and(|o| o.ask_side),
        }
    }

    fn bytes(&self) -> usize {
        // The two counts of an `Arc`.
        let counts = 2 * std::mem::size_of::<usize>();
        counts
            + std::mem::size_of_val(&*self.bins)
            + self
                .orders
                .as_deref()
                .map_or(0, |orders| counts + std::mem::size_of_val(orders))
    }
}

/// **The arrays a pair worked out**, each with the bytes it was worked out
/// of: what the pair's next state carries over where they are the same.
#[derive(Debug, Clone, Default)]
pub(crate) struct Arrays(Vec<(Arc<[u8]>, Bins)>);

impl Arrays {
    /// The bins of `array`, whose bytes are `data`: those `before` worked
    /// out of the same allocation, or worked out now.
    pub(crate) fn bins(&mut self, before: &Arrays, data: &Arc<[u8]>, array: &BinArray<'_>) -> Bins {
        let same = |held: &&(Arc<[u8]>, Bins)| Arc::ptr_eq(&held.0, data);
        if let Some((_, bins)) = self.0.iter().find(same) {
            return bins.clone();
        }
        let bins = match before.0.iter().find(same) {
            Some((_, bins)) => bins.clone(),
            None => Bins::of(array),
        };
        if self.0.capacity() == 0 {
            self.0.reserve_exact(before.0.len().max(2));
        }
        self.0.push((Arc::clone(data), bins.clone()));
        bins
    }
}

/// **Where a walk is after an array**: what the program's search finds
/// next, and what the account there is.
#[derive(Debug, Clone)]
pub(crate) enum Found {
    /// No array with liquidity is left that way, or the scale ends.
    Whole,
    /// The search itself is refused.
    Unsearched(Refusal),
    /// An array past the most a leg names.
    Past,
    /// An array the caller does not hold, or the chain does not have.
    Missing(Refusal),
    /// An account that is not the array.
    Refused(Refusal),
    /// The array, the places of its bins the walk crosses, and whether the
    /// walk ends with it: at the pair's last bin, or the scale's.
    Array {
        bins: Bins,
        from: u16,
        to: u16,
        ends: bool,
    },
}

impl Found {
    /// The array of `bins`, the walk in it from bin `first` to bin `last`,
    /// one of them the lower.
    pub(crate) fn array(bins: Bins, first: i32, last: i32, ends: bool) -> Found {
        let (low, high) = (first.min(last), first.max(last));
        // Seventy at most.
        let from = bins.bins.partition_point(|held| held.id < low) as u16;
        let to = bins.bins.partition_point(|held| held.id <= high) as u16;
        Found::Array {
            bins,
            from,
            to,
            ends,
        }
    }

    /// Whether a walk goes no further.
    pub(crate) fn last(&self) -> bool {
        !matches!(self, Found::Array { ends: false, .. })
    }
}

/// How a walk over what was worked out ended.
pub(crate) enum Ended {
    /// As its caller said, or with the last array, or past what the walk
    /// allows.
    Here,
    /// Before an array that is not held or not on chain.
    Missing(Refusal),
}

/// **What a pair's quotes read.**
#[derive(Debug, Clone)]
pub(crate) struct Read {
    /// The first bins of its walks, laid flat.
    pub(crate) laid: Ways,
    /// What token X's mint withholds, then token Y's, as each is refused.
    pub(crate) fees: [Result<Option<TransferFeeConfig>, Refusal>; 2],
    /// The walks of a swap that sells X, then of one that buys it.
    pub(crate) walks: [Box<[Found]>; 2],
    pub(crate) arrays: Arrays,
}

impl Read {
    /// **The walk of a swap**, `swap_for_y` or the other way, as far as
    /// `walk` allows: each bin that holds something, in the swap's order,
    /// but for the first `skip`, until `each` says to stop.
    pub(crate) fn walk(
        &self,
        swap_for_y: bool,
        walk: Walk,
        skip: u16,
        mut each: impl FnMut(i32, &Bin) -> Result<bool, Refusal>,
    ) -> Result<Ended, Refusal> {
        let most = usize::from(walk.0).min(ARRAYS_MOST);
        let mut skip = usize::from(skip);
        for (named, found) in self.walks[usize::from(!swap_for_y)].iter().enumerate() {
            match found {
                Found::Whole => return Ok(Ended::Here),
                Found::Unsearched(refusal) => return Err(refusal.clone()),
                _ if named == most => return Ok(Ended::Here),
                Found::Past => return Ok(Ended::Here),
                Found::Missing(refusal) => return Ok(Ended::Missing(refusal.clone())),
                Found::Refused(refusal) => return Err(refusal.clone()),
                Found::Array {
                    bins,
                    from,
                    to,
                    ends,
                } => {
                    let crossed = bins.bins.get(usize::from(*from)..usize::from(*to));
                    let crossed = crossed.unwrap_or(&[]);
                    let passed = skip.min(crossed.len());
                    skip -= passed;
                    let mut go = true;
                    if swap_for_y {
                        for held in crossed.iter().rev().skip(passed) {
                            go = each(held.id, &bins.bin(held))?;
                            if !go {
                                break;
                            }
                        }
                    } else {
                        for held in &crossed[passed..] {
                            go = each(held.id, &bins.bin(held))?;
                            if !go {
                                break;
                            }
                        }
                    }
                    if !go || *ends {
                        return Ok(Ended::Here);
                    }
                }
            }
        }
        Ok(Ended::Here)
    }

    /// What it keeps past its own size: the two walks, the arrays and
    /// their bins.
    pub(crate) fn bytes(&self) -> usize {
        self.walks
            .iter()
            .map(|walk| std::mem::size_of_val(&**walk))
            .sum::<usize>()
            + self.arrays.0.capacity() * std::mem::size_of::<(Arc<[u8]>, Bins)>()
            + self.arrays.0.iter().map(|(_, b)| b.bytes()).sum::<usize>()
            + self.laid.bytes()
    }
}
