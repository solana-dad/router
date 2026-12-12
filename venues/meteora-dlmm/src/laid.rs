//! **A pair's walks, laid flat** ([`dad_num::laid`]) when its accounts
//! stand: what an exact input reads before anything else, and mostly all
//! it reads.
//!
//! A bin whose fee is on the input takes `cost`, what its layers cost, and
//! the fee on top; a swap goes on past it iff what is left of its input,
//! less the fee inside it, is more than `cost`. Both are the state's and
//! the rate's. So the bins an amount goes past are found among sums of
//! what they take: an amount a sum is not under stops in that bin, as one
//! that took the whole of it leaves nothing past the fee; one that is two
//! or more over it goes past; one over it, the rounding of the fee decides,
//! and the loop is asked.
//!
//! The rate of a bin is the references' and the bin's, and the references
//! are what the clock makes of them, one of three things
//! ([`crate::price::Regime`]): the sums are laid for each, everything else
//! once. The first [`DENSE`] bins with something to sell are marked one by
//! one, and then one in [`STRIDE`], up to [`FAR`] and to the work of
//! [`WORK`]: a swap that ends past a mark walks on from it in the loop. The
//! fee on the output and a pinned output are the loop's, and so is a bin
//! with orders, where a swap ends in it.

use std::sync::Arc;

use dad_num::laid::{first_not_under, lines_of, sum, Line, List};
use dad_venue::Refusal;

use crate::accounts::Bin;
use crate::price::{last_bin, whole_bin, Fees, Layers, OnNet, Walked, REGIMES};

/// The turns marked one by one, the first.
const DENSE: usize = 8;
/// And then one in these.
const STRIDE: usize = 8;
/// The most turns laid.
const FAR: usize = 256;
/// The most work a walk is laid for: a bin is one, and so is a rate worked
/// out for it, where the references of a regime make it another's.
const WORK: usize = 320;
/// The most marks of a way.
const MARKS: usize = DENSE + (FAR - DENSE).div_ceil(STRIDE);

/// **A walk before one of its turns**, with the bin the turn is in, and
/// what the turns before it add up to but for their fees.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mark {
    price: u128,
    /// What the bin sells, and what it costs.
    sell: u64,
    cost: u64,
    id: i32,
    /// The turns before it, and the bins kept passed.
    turns: u16,
    passed: u16,
    /// What they took, fees apart, and paid.
    input: u64,
    paid: u64,
    /// The next mark is the next turn, and the bin has no orders.
    plain: bool,
}

impl Mark {
    const NONE: Mark = Mark {
        price: 0,
        sell: 0,
        cost: 0,
        id: 0,
        turns: 0,
        passed: 0,
        input: 0,
        paid: 0,
        plain: false,
    };

    fn line(&self) -> Line {
        let places =
            u64::from(self.id as u32) | u64::from(self.turns) << 32 | u64::from(self.passed) << 48;
        Line::of([
            self.price as u64,
            (self.price >> 64) as u64,
            self.sell,
            self.cost,
            self.input,
            self.paid,
            places,
            u64::from(self.plain),
        ])
    }

    fn of(line: &Line) -> Mark {
        let [p0, p1, sell, cost, input, paid, places, plain] = *line.words();
        Mark {
            price: u128::from(p0) | u128::from(p1) << 64,
            sell,
            cost,
            id: places as u32 as i32,
            turns: (places >> 32) as u16,
            passed: (places >> 48) as u16,
            input,
            paid,
            plain: plain != 0,
        }
    }
}

/// The first bin of a walk that sells, beside the pair's other numbers: a
/// swap that ends in it reads no line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct First {
    price: [u64; 2],
    sell: u64,
    cost: u64,
    /// What it takes, fee included, by regime: nothing where a swap that
    /// ends in it is not answered from here.
    takes: [u64; REGIMES.len()],
    id: i32,
}

impl First {
    const NONE: First = First {
        price: [0; 2],
        sell: 0,
        cost: 0,
        takes: [0; REGIMES.len()],
        id: 0,
    };

    fn price(&self) -> u128 {
        u128::from(self.price[0]) | u128::from(self.price[1]) << 64
    }
}

/// Where a walk's lines are: its marks, and the sums of each lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Path {
    laid: bool,
    /// The walk has its end after the last mark.
    over: bool,
    marks: u8,
    at: u8,
    sums: [u8; REGIMES.len()],
}

/// **A pair's walks, laid**, the sale of X first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ways {
    first: [First; 2],
    paths: [Path; 2],
    /// None where nothing is laid.
    lines: Option<Arc<[Line]>>,
}

/// **A walk gone on past some of its bins.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Resumed {
    /// The bins kept passed, and the turns among them.
    pub(crate) passed: u16,
    pub(crate) turns: u32,
    /// What they took of the input, fees included, what they paid, and the
    /// fees.
    pub(crate) taken: u64,
    pub(crate) paid: u64,
    pub(crate) fee: u64,
}

/// What an amount comes to in a walk laid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Asked {
    /// Its end.
    Ends(Walked),
    /// The loop, from its start or from there.
    On(Option<Resumed>),
}

impl Ways {
    /// None laid.
    pub(crate) fn none() -> Ways {
        Ways {
            first: [First::NONE; 2],
            paths: Default::default(),
            lines: None,
        }
    }

    /// A word of each line a swap reads first.
    #[inline]
    pub(crate) fn touch(&self, swap_for_y: bool, amount: u64) -> u64 {
        let way = usize::from(!swap_for_y);
        let (first, path) = (&self.first[way], &self.paths[way]);
        let (sums, at) = (usize::from(path.sums[0]), usize::from(path.at));
        let far = amount > first.takes[0];
        first.sell ^ dad_num::laid::touch(self.lines(), far, [sums, at, at + 1])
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

    /// **The first bin that sells**, its price and its place, where the walk
    /// is laid.
    pub(crate) fn next(&self, swap_for_y: bool) -> Option<(u128, i32)> {
        let way = usize::from(!swap_for_y);
        let first = &self.first[way];
        self.paths[way].laid.then(|| (first.price(), first.id))
    }

    /// **Where an exact input of `amount` ends**, or where the loop takes
    /// it on from.
    #[inline]
    pub(crate) fn ask(&self, swap_for_y: bool, fees: &Fees, amount: u64) -> Result<Asked, Refusal> {
        let way = usize::from(!swap_for_y);
        let (first, path) = (&self.first[way], &self.paths[way]);
        let lane = fees.regime() as usize;
        if amount <= first.takes[lane] {
            let sells = (first.price(), first.sell, first.cost);
            let last = fees
                .rate(first.id)
                .and_then(|rate| last_bin(sells, swap_for_y, amount, rate));
            if let Some((paid, fee)) = last {
                return Ok(Asked::Ends(Walked {
                    amount: paid,
                    fee,
                    turns: 1,
                }));
            }
        }
        if !path.laid {
            return Ok(Asked::On(None));
        }
        let count = usize::from(path.marks);
        let all = self.lines();
        let lines = |at: u8, count: usize| all.get(usize::from(at)..usize::from(at) + count);
        let (Some(sums), Some(marks)) = (
            lines(path.sums[lane], count.div_ceil(8)),
            lines(path.at, count + 1),
        ) else {
            return Ok(Asked::On(None));
        };
        let (mut at, _) = first_not_under(sums, count, amount);
        let taken = |at: usize| at.checked_sub(1).and_then(|at| sum(sums, at)).unwrap_or(0);
        let one_over = at > 0 && amount - taken(at) == 1;
        // One over a sum, what the fee rounds to decides whether the bin
        // is gone past.
        at -= usize::from(one_over);
        let Some(mark) = marks.get(at).map(Mark::of) else {
            return Ok(Asked::On(None));
        };
        let taken = taken(at);
        let fee = taken - mark.input;
        if at == count && path.over {
            return Err(Refusal::NoDepth);
        }
        if mark.plain && !one_over {
            let sells = (mark.price, mark.sell, mark.cost);
            let last = fees
                .rate(mark.id)
                .and_then(|rate| last_bin(sells, swap_for_y, amount - taken, rate))
                .and_then(|(paid, last)| {
                    Some(Walked {
                        amount: mark.paid.checked_add(paid)?,
                        fee: fee.checked_add(last)?,
                        turns: u32::from(mark.turns) + 1,
                    })
                });
            if let Some(walked) = last {
                return Ok(Asked::Ends(walked));
            }
        }
        Ok(Asked::On(Some(Resumed {
            passed: mark.passed,
            turns: u32::from(mark.turns),
            taken,
            paid: mark.paid,
            fee,
        })))
    }
}

/// The most lines of a pair's walks.
const LINES: usize = 2 * (REGIMES.len() * MARKS.div_ceil(8) + MARKS + 1);

/// **The walks of a pair being laid**, in place.
pub(crate) struct Builder {
    ways: Ways,
    lines: List<Line, LINES>,
}

/// **One walk being laid.**
pub(crate) struct Layer<'a> {
    swap_for_y: bool,
    orders: bool,
    fees: &'a [Fees; REGIMES.len()],
    /// The last rate of each lane, by the accumulator it is of.
    rates: [Option<(u64, OnNet)>; REGIMES.len()],
    /// The lanes that differ: one where no rate moves.
    lanes: usize,
    marks: [Mark; MARKS + 1],
    /// What is taken up to each mark, by lane.
    taken: [[u64; MARKS + 1]; REGIMES.len()],
    count: usize,
    work: usize,
    /// Where the walk is: what the next mark says.
    turns: usize,
    passed: usize,
    input: u64,
    paid: u64,
    sums: [u64; REGIMES.len()],
}

/// The fee where the accumulator is `accumulator`, `last` where it is the
/// last one's: as it is at its maximum, past the bins near the reference.
fn rate_at(
    fees: &Fees,
    accumulator: u64,
    last: &mut Option<(u64, OnNet)>,
    work: &mut usize,
) -> Option<OnNet> {
    match last {
        Some((of, rate)) if *of == accumulator => Some(*rate),
        _ => {
            *work += 1;
            let rate = OnNet::at(fees.rate_of(accumulator)?)?;
            *last = Some((accumulator, rate));
            Some(rate)
        }
    }
}

impl Layer<'_> {
    /// Lays the next bin of the walk: `false` where it cannot be gone past,
    /// or no more are laid.
    pub(crate) fn bin(&mut self, id: i32, bin: &Bin) -> bool {
        let layers = Layers::of(bin, self.swap_for_y, self.orders);
        if layers.most() == 0 {
            self.passed += 1;
            return true;
        }
        if self.turns == FAR || self.work >= WORK || bin.price == 0 {
            return false;
        }
        self.work += 1;
        let Some((sell, cost)) = whole_bin(&layers) else {
            return false;
        };
        let mut sums = self.sums;
        // Past the bins near the references every lane's rate is one.
        let mut beside: Option<(u64, u64)> = None;
        let lanes = sums.iter_mut().zip(self.fees).zip(&mut self.rates);
        for ((sum, fees), last) in lanes.take(self.lanes) {
            let takes = match (fees.accumulator(id), beside) {
                (Some(at), Some((of, takes))) if at == of => Some(takes),
                (Some(at), _) => rate_at(fees, at, last, &mut self.work)
                    .and_then(|rate| cost.checked_add(rate.of(cost)?))
                    .inspect(|takes| beside = Some((at, *takes))),
                (None, _) => None,
            };
            let Some(next) = takes.and_then(|takes| sum.checked_add(takes)) else {
                return false;
            };
            *sum = next;
        }
        let (Some(input), Some(paid)) = (self.input.checked_add(cost), self.paid.checked_add(sell))
        else {
            return false;
        };
        let turn = self.turns;
        if turn < DENSE || (turn - DENSE).is_multiple_of(STRIDE) {
            self.mark(Mark {
                price: bin.price,
                sell,
                cost,
                id,
                plain: layers.sell[0] == sell,
                ..Mark::NONE
            });
        } else if let Some(mark) = self.marks.get_mut(self.count - 1) {
            mark.plain = false;
        }
        (self.sums, self.input, self.paid) = (sums, input, paid);
        self.turns += 1;
        self.passed += 1;
        true
    }

    /// Marks where the walk is.
    fn mark(&mut self, bin: Mark) {
        // Two hundred and fifty-six turns, of eight arrays of seventy bins
        // at most.
        self.marks[self.count] = Mark {
            turns: self.turns as u16,
            passed: self.passed as u16,
            input: self.input,
            paid: self.paid,
            ..bin
        };
        for (taken, sum) in self.taken.iter_mut().zip(self.sums) {
            taken[self.count] = sum;
        }
        self.count += 1;
    }
}

impl Builder {
    pub(crate) fn new() -> Builder {
        Builder {
            ways: Ways::none(),
            lines: List::new(Line::EMPTY),
        }
    }

    /// **Lays a walk**, `swap_for_y` or the other way, of a swap whose fee
    /// is on the input and is one of `fees`, by regime, `moves` where they
    /// differ: `bins` hands it the walk's bins ([`Layer::bin`]), and
    /// answers whether the walk has its end after the last.
    pub(crate) fn lay(
        &mut self,
        swap_for_y: bool,
        orders: bool,
        fees: &[Fees; REGIMES.len()],
        moves: bool,
        bins: impl FnOnce(&mut Layer<'_>) -> bool,
    ) {
        let mut layer = Layer {
            swap_for_y,
            orders,
            fees,
            rates: [None; REGIMES.len()],
            lanes: if moves { REGIMES.len() } else { 1 },
            marks: [Mark::NONE; MARKS + 1],
            taken: [[0; MARKS + 1]; REGIMES.len()],
            count: 0,
            work: 0,
            turns: 0,
            passed: 0,
            input: 0,
            paid: 0,
            sums: [0; REGIMES.len()],
        };
        let over = bins(&mut layer);
        let count = layer.count;
        if count == 0 {
            return;
        }
        layer.mark(Mark::NONE);
        let way = usize::from(!swap_for_y);
        let mut path = Path {
            laid: true,
            over,
            marks: place(count),
            at: 0,
            sums: [0; REGIMES.len()],
        };
        for lane in 0..layer.lanes {
            path.sums[lane] = place(self.lines.all().len());
            let taken = &layer.taken[lane][1..=count];
            for sums in lines_of(taken.iter().copied()) {
                self.lines.push(sums);
            }
        }
        path.at = place(self.lines.all().len());
        let marks = &layer.marks[..=count];
        for mark in marks {
            self.lines.push(mark.line());
        }
        let mut takes = [0, 1, 2].map(|lane: usize| layer.taken[lane][1]);
        if layer.lanes == 1 {
            (path.sums, takes) = ([path.sums[0]; 3], [takes[0]; 3]);
        }
        let first = &marks[0];
        self.ways.paths[way] = path;
        self.ways.first[way] = First {
            price: [first.price as u64, (first.price >> 64) as u64],
            sell: first.sell,
            cost: first.cost,
            takes: if first.plain { takes } else { [0; 3] },
            id: first.id,
        };
    }

    /// The walks laid.
    pub(crate) fn done(self) -> Ways {
        Ways {
            lines: match self.lines.all() {
                [] => None,
                lines => Some(Arc::from(lines)),
            },
            ..self.ways
        }
    }
}

/// A place among a pair's lines, or a count of them.
fn place(at: usize) -> u8 {
    at as u8
}

const _: () = assert!(LINES <= u8::MAX as usize);

#[cfg(test)]
mod tests;
