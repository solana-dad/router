//! **A walk laid flat**: the first turns of a swap's loop, each crossed
//! whole, as sums in the order the loop makes them, so that a quote finds
//! the turn its amount ends in by comparing.
//!
//! In a state that stands, what a turn takes to be crossed whole and what
//! it pays depend on nothing of the query: the range it walks, the
//! liquidity in it and the rate it is charged are the state's. A turn that
//! takes `n` at a rate of `r` millionths is crossed by what is left of an
//! exact input iff `⌊left · (10⁶ − r) / 10⁶⌋ ≥ n`, which is
//! `left ≥ ⌈n · 10⁶ / (10⁶ − r)⌉ = n + ⌈n · r / (10⁶ − r)⌉`: the amount
//! and the fee the loop then takes of it. So the turns an exact input
//! crosses are those whose sum of what they take is not past it; of an
//! exact output, those whose sum of what they pay is not. The loop's
//! arithmetic is left to the one turn that is not crossed whole.
//!
//! A fee that comes out of the output is none of what a turn takes: there
//! `n` is all of it, and what it pays is the output less its fee.
//!
//! A walk is marked after each of its first turns, and then after every
//! [`STRIDE`] of them: an amount that ends in several turns between two
//! marks is the loop's from the first of the two, and one past the walk's
//! end, where that is laid, is refused by its sum.
//!
//! The marks lie in lines of memory: what each takes, summed, eight to a
//! line, and a line a mark ([`Turn`]). Walks that start alike and are
//! charged by other rates share the lines of the turns they have in
//! common. Nothing here allocates.

use crate::cl::{last_turn_in, last_turn_out, turn_input, whole_turn};

/// Sixty-four bytes, where a line of memory starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(align(64))]
pub struct Line([u64; 8]);

impl Line {
    /// Nothing written.
    pub const EMPTY: Line = Line([0; 8]);

    /// Eight words.
    pub const fn of(words: [u64; 8]) -> Line {
        Line(words)
    }

    /// The words.
    pub const fn words(&self) -> &[u64; 8] {
        &self.0
    }

    /// The line of a turn, with the rate of another walk in `lane`.
    pub fn rate(&mut self, lane: usize, rate: u32) {
        self.0[7] |= u64::from(rate) << (RATE * lane as u32);
    }
}

/// The walks that can share a line, each with its rate in it.
pub const LANES: usize = 3;

/// **Where a walk is between two turns.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Under 2⁹⁶.
    pub sqrt_price: u128,
    /// The liquidity in range.
    pub liquidity: u128,
    /// The pool's tick, where the venue's loop keeps one: within 2¹⁹ of
    /// zero.
    pub tick: i32,
    /// The venue's.
    pub mark: i32,
}

/// **A walk before one of its turns**: where it is, and what the turns
/// before it add up to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Turn {
    pub place: Place,
    /// The turns before it, and the ticks they crossed: under 2¹².
    pub turns: u16,
    pub stops: u16,
    /// What the turns before it took, a fee on the input included.
    pub taken: u64,
    /// That, less their fees: counted round a u64, where the fees are of
    /// the output.
    pub input: u64,
    /// What they paid, a fee on the output taken.
    pub paid: u64,
    /// The turn's rate, in millionths: under 2²⁰.
    pub rate: u32,
}

/// Where the rate of a lane is in its word, and the bits it has.
const RATE: u32 = 20;

/// **Where a turn's fee comes from.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeOn {
    /// On top of what the turn takes.
    Input,
    /// Out of what it pays.
    Output,
}

impl Turn {
    /// The start of a walk at `place`.
    pub const fn at(place: Place) -> Turn {
        Turn {
            place,
            turns: 0,
            stops: 0,
            taken: 0,
            input: 0,
            paid: 0,
            rate: 0,
        }
    }

    /// The start of no walk.
    pub const NONE: Turn = Turn::at(Place {
        sqrt_price: 0,
        liquidity: 0,
        tick: 0,
        mark: 0,
    });

    /// What the fees of the turns before it add up to.
    pub fn fee(&self) -> u64 {
        self.taken.wrapping_sub(self.input)
    }

    /// An atom trades in it.
    fn trades(&self) -> Next {
        Next::At {
            sqrt_price: self.place.sqrt_price,
            rate: self.rate,
        }
    }

    /// Whether two turns are one but for their rates and what the fees of
    /// the turns before them add up to.
    pub fn alike(&self, other: &Turn) -> bool {
        let but = |turn: &Turn| Turn {
            taken: 0,
            rate: 0,
            ..*turn
        };
        but(self) == but(other)
    }

    /// Its line, with its rate in `lane`.
    pub fn line(&self, lane: usize) -> Line {
        let half = |x: u128| [x as u64, (x >> 64) as u64];
        let place = &self.place;
        let ([p0, p1], [l0, l1]) = (half(place.sqrt_price), half(place.liquidity));
        let venue = u64::from(place.mark as u32)
            | u64::from(self.stops) << 32
            | u64::from(place.tick as u32) << 44;
        let p1 = (p1 & u64::from(u32::MAX)) | u64::from(self.turns) << 32;
        let mut line = Line([p0, p1, l0, l1, self.input, self.paid, venue, 0]);
        line.rate(lane, self.rate);
        line
    }

    fn of(line: &Line, lane: usize, taken: u64) -> Turn {
        let [p0, p1, l0, l1, input, paid, venue, rates] = line.0;
        let whole = |low: u64, high: u64| u128::from(low) | (u128::from(high) << 64);
        Turn {
            place: Place {
                sqrt_price: whole(p0, p1 & u64::from(u32::MAX)),
                liquidity: whole(l0, l1),
                tick: ((venue as i64) >> 44) as i32,
                mark: venue as u32 as i32,
            },
            turns: (p1 >> 32) as u16,
            stops: (venue >> 32) as u16 & 0xfff,
            taken,
            input,
            paid,
            rate: (rates >> (RATE * lane as u32)) as u32 & ((1 << RATE) - 1),
        }
    }

    /// **The sums after this turn, crossed whole**: `input` goes in and
    /// `output` comes out, its fee on the one or out of the other. `None`
    /// where a sum is past a u64, or the rate is the whole.
    pub fn after(&self, input: u64, output: u64, fee_on: FeeOn) -> Option<Turn> {
        let (taken, fee, paid) = match fee_on {
            FeeOn::Input => {
                let fee = charged(input, self.rate)?;
                (input.checked_add(fee)?, fee, output)
            }
            FeeOn::Output => {
                let fee = charged_out(output, self.rate)?;
                (input, fee, output.checked_sub(fee)?)
            }
        };
        // The fees of the output are a sum of their own.
        self.fee().checked_add(fee)?;
        Some(Turn {
            taken: self.taken.checked_add(taken)?,
            input: self.input.wrapping_add(taken).wrapping_sub(fee),
            paid: self.paid.checked_add(paid)?,
            ..*self
        })
    }
}

/// `⌈output · rate / 10⁶⌉`: the fee out of `output`.
fn charged_out(output: u64, rate: u32) -> Option<u64> {
    if rate >= 1_000_000 {
        return None;
    }
    // Two parts, the whole millions and the rest: no product past a u64.
    let (millions, rest) = (output / 1_000_000, output % 1_000_000);
    let rate = u64::from(rate);
    Some(millions * rate + (rest * rate).div_ceil(1_000_000))
}

/// `⌈input · rate / (10⁶ − rate)⌉`: the fee on top of `input`.
pub(crate) fn charged(input: u64, rate: u32) -> Option<u64> {
    let kept = 1_000_000u32.checked_sub(rate).filter(|kept| *kept != 0)?;
    match input.checked_mul(u64::from(rate)) {
        Some(product) => Some(product.div_ceil(u64::from(kept))),
        None => {
            let product = u128::from(input) * u128::from(rate);
            u64::try_from(product.div_ceil(u128::from(kept))).ok()
        }
    }
}

/// **Where an amount ends in a walk laid flat.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ends {
    /// With a turn it crosses whole, nothing left: what the walk is past
    /// it.
    With(Turn),
    /// Inside this turn.
    In(Turn),
    /// Inside the turns from this one to the next mark.
    From(Turn),
    /// Past the last mark: what the walk is there.
    Past(Turn),
}

/// **A walk laid flat**: its start and its marks, the last what the walk is
/// past the turns laid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Laid<'a> {
    /// The sums up to each mark after the start, one after the other.
    pub sums: &'a [Line],
    /// The first lines of the start and the marks, and the others.
    pub first: &'a [Line],
    pub rest: &'a [Line],
    /// The marks after the start.
    pub marks: usize,
    /// Where its rates are in them.
    pub lane: usize,
}

/// **The lines of `sums`**, which never fall: eight to a line, the room
/// after the last the most a sum can be.
pub fn lines_of(sums: impl Iterator<Item = u64>) -> impl Iterator<Item = Line> {
    let mut sums = sums.peekable();
    core::iter::from_fn(move || {
        sums.peek()?;
        Some(Line([(); 8].map(|()| sums.next().unwrap_or(u64::MAX))))
    })
}

/// The lines of the sums of `walk`: its start, and its marks.
pub fn sums(walk: &[Turn]) -> impl Iterator<Item = Line> + '_ {
    let next = walk.get(1..).unwrap_or_default();
    lines_of(next.iter().map(|turn| turn.taken))
}

/// **The first of `count` sums not under `amount`**, and whether it is
/// `amount`: `count` where all are under it.
#[inline]
pub fn first_not_under(sums: &[Line], count: usize, amount: u64) -> (usize, bool) {
    // Sum by sum, and not a count of those under the amount: where it ends
    // is guessed while the sums are fetched, and its turn's line with them.
    for (at, line) in sums.iter().enumerate() {
        for (sum, place) in line.0.iter().zip(8 * at..) {
            if *sum >= amount {
                // The room after the last sum is the most a sum can be.
                return (place.min(count), *sum == amount && place < count);
            }
        }
    }
    (count, false)
}

/// Sum `at`, from zero: what is summed up to the end of turn `at`.
#[inline]
pub fn sum(sums: &[Line], at: usize) -> Option<u64> {
    Some(sums.get(at / 8)?.0[at % 8])
}

impl Laid<'_> {
    /// Mark `at`, the start being zero.
    #[inline]
    pub fn turn(&self, at: usize) -> Option<Turn> {
        let line = match at.checked_sub(self.first.len()) {
            None => &self.first[at],
            Some(at) => self.rest.get(at)?,
        };
        let taken = match at.checked_sub(1) {
            None => 0,
            Some(last) => sum(self.sums, last)?,
        };
        Some(Turn::of(line, self.lane, taken))
    }

    /// **Where an exact input of `amount` ends**, not zero: short of the
    /// first mark whose sum is not under it.
    #[inline]
    pub fn input(&self, amount: u64) -> Option<Ends> {
        let (at, with) = first_not_under(self.sums, self.marks, amount);
        self.at(at, with)
    }

    /// **Where an exact output of `amount` ends**, not zero.
    pub fn output(&self, amount: u64) -> Option<Ends> {
        for at in 0..self.marks {
            let paid = self.turn(at + 1)?.paid;
            if paid >= amount {
                return self.at(at, paid == amount);
            }
        }
        self.at(self.marks, false)
    }

    /// What is past mark `at`, where the next is reached `with` the whole
    /// amount or not.
    #[inline]
    fn at(&self, at: usize, with: bool) -> Option<Ends> {
        if at == self.marks {
            return Some(Ends::Past(self.turn(at)?));
        }
        // One turn from a mark to the next, up to the last marked so.
        let single = at < MOST;
        // Of several turns, the last may take nothing: an amount that is
        // done before them has made fewer.
        let with = with && single;
        let turn = self.turn(at + usize::from(with))?;
        Some(if with {
            Ends::With(turn)
        } else if single {
            Ends::In(turn)
        } else {
            Ends::From(turn)
        })
    }
}

/// The turns of a walk marked one by one, the first.
pub const MOST: usize = 12;

/// Past them, the turns from one mark to the next.
pub const STRIDE: usize = 8;

/// The most turns of a walk laid. What it costs to lay them bounds it: of
/// six walks to here, no turn of which is another's, it is a few tens of
/// microseconds.
pub const FAR: usize = 36;

/// The most marks of a walk, its start and its end with them.
const MARKS: usize = 1 + MOST + (FAR - MOST).div_ceil(STRIDE);

/// **What an amount past the turns laid comes to.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Then {
    /// The loop, from there.
    #[default]
    Loop,
    /// The walk's end: no depth.
    Over,
    /// For an exact input, a turn no amount crosses; for an exact output,
    /// the loop.
    Open,
}

/// A walk's first turn, and where its lines are: its sums, the lines it
/// shares with the walks beside it, and those of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Path {
    /// What the first turn takes to be crossed whole, and its rate: an
    /// exact input that ends inside it reads no line.
    first_takes: u64,
    first_rate: u32,
    laid: bool,
    then: Then,
    marks: u8,
    /// The arrays of ticks it comes to, as the venue counted them.
    arrays: u8,
    sums: u8,
    first: u8,
    shared: u8,
    rest: u8,
}

/// **The walks of a pool laid**: by way, down first, then by lane. Their
/// lines are beside them, in one slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Paths([[Path; LANES]; 2]);

/// **One walk laid.**
#[derive(Debug, Clone, Copy)]
pub struct Walk<'a> {
    lines: &'a [Line],
    path: &'a Path,
    lane: usize,
    a_to_b: bool,
}

/// **A walk gone on by turns crossed whole.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resumed {
    pub place: Place,
    /// The ticks crossed.
    pub stops: u16,
    pub turns: u32,
    /// Of the amount asked, what the turns did.
    pub gone: u64,
    /// The other side of it.
    pub calculated: u64,
    pub fee: u64,
}

/// **Where the next atom of a swap trades** in a walk laid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// At this price, in a turn of this rate.
    At { sqrt_price: u128, rate: u32 },
    /// Nowhere in it.
    NoDepth,
    /// Past the turns laid, or the loop's to say.
    On,
}

/// What an amount comes to in a walk laid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// Its end: the other side of it, the fees, the turns.
    Ends { amount: u64, fee: u64, turns: u32 },
    /// Past the walk's end.
    NoDepth,
    /// The loop, from its start or from there.
    On(Option<Resumed>),
}

/// A word of each of the lines `at` of `lines`, where `far`; else of the
/// first of them. No branch is taken on `far`.
#[inline]
pub fn touch<const N: usize>(lines: &[Line], far: bool, at: [usize; N]) -> u64 {
    let far = usize::from(far);
    at.into_iter().fold(0, |words, at| {
        words ^ lines.get(at * far).map_or(0, |line| line.0[0])
    })
}

impl Paths {
    /// A word of each line a swap of `amount` that way reads first: the
    /// path's own, and where the amount goes past its first turn, the
    /// first sums and turns of `lines`. No branch is taken on the amount.
    #[inline]
    pub fn touch(&self, lines: &[Line], a_to_b: bool, amount: u64) -> u64 {
        let path = &self.0[usize::from(!a_to_b)][0];
        touch(
            lines,
            amount >= path.first_takes,
            [
                usize::from(path.sums),
                usize::from(path.first),
                usize::from(path.first) + 1,
                usize::from(path.rest),
                usize::from(path.rest) + 1,
            ],
        )
    }

    /// The walk of one way in `lane`, where it is laid: `lines` are the
    /// pool's.
    #[inline]
    pub fn walk<'a>(&'a self, lines: &'a [Line], a_to_b: bool, lane: usize) -> Option<Walk<'a>> {
        let path = self.0[usize::from(!a_to_b)].get(lane)?;
        path.laid.then_some(Walk {
            lines,
            path,
            lane,
            a_to_b,
        })
    }
}

impl<'a> Walk<'a> {
    /// The arrays of ticks its turns come to, as the venue counted them: a
    /// walk of fewer is not this one.
    pub fn arrays(&self) -> usize {
        usize::from(self.path.arrays)
    }

    /// Its lane.
    pub fn lane(&self) -> usize {
        self.lane
    }

    /// What comes past its last turn.
    pub fn then(&self) -> Then {
        self.path.then
    }

    /// Its turns, in their lines.
    pub fn turns(&self) -> Option<Laid<'a>> {
        let path = self.path;
        let marks = usize::from(path.marks);
        let lines = |at: u8, count: usize| {
            let at = usize::from(at);
            self.lines.get(at..at + count)
        };
        let shared = usize::from(path.shared);
        Some(Laid {
            sums: lines(path.sums, marks.div_ceil(8))?,
            first: lines(path.first, shared)?,
            rest: lines(path.rest, (marks + 1).checked_sub(shared)?)?,
            marks,
            lane: self.lane,
        })
    }

    /// **Where the next atom trades**: the first turn with liquidity that
    /// goes anywhere, which is the first to take anything. `sqrt_price` is
    /// where the walk starts.
    #[inline]
    pub fn next(&self, sqrt_price: u128) -> Next {
        if self.path.first_takes > 0 {
            return Next::At {
                sqrt_price,
                rate: self.path.first_rate,
            };
        }
        let Some(turns) = self.turns() else {
            return Next::On;
        };
        for at in 0..turns.marks {
            if sum(turns.sums, at).is_some_and(|taken| taken > 0) {
                return match turns.turn(at).filter(|_| at < MOST) {
                    Some(turn) => turn.trades(),
                    None => Next::On,
                };
            }
        }
        match (self.path.then, turns.turn(turns.marks)) {
            (Then::Open, Some(turn)) => turn.trades(),
            (Then::Over, _) => Next::NoDepth,
            (Then::Open | Then::Loop, _) => Next::On,
        }
    }

    /// **Where a swap of `amount` ends**, the input or the output pinned,
    /// or where the loop takes it on from. `sqrt_price` and `liquidity`
    /// are where the walk starts.
    #[inline]
    pub fn ask(
        &self,
        (sqrt_price, liquidity): (u128, u128),
        fee_on: FeeOn,
        exact_in: bool,
        amount: u64,
    ) -> Asked {
        if exact_in && amount < self.path.first_takes {
            let last = self.last_in(sqrt_price, liquidity, self.path.first_rate, fee_on, amount);
            if let Some((amount, fee)) = last {
                return Asked::Ends {
                    amount,
                    fee,
                    turns: 1,
                };
            }
        }
        let ends = self.turns().and_then(|turns| {
            if exact_in {
                turns.input(amount)
            } else {
                turns.output(amount)
            }
        });
        let turn = match ends {
            Some(Ends::With(turn)) => {
                return Asked::Ends {
                    amount: if exact_in { turn.paid } else { turn.taken },
                    fee: turn.fee(),
                    turns: u32::from(turn.turns),
                }
            }
            Some(Ends::In(turn)) => turn,
            Some(Ends::From(turn)) => return resumed(&turn, exact_in),
            Some(Ends::Past(turn)) => match self.path.then {
                Then::Open if exact_in => turn,
                Then::Over => return Asked::NoDepth,
                Then::Open | Then::Loop => return resumed(&turn, exact_in),
            },
            None => return Asked::On(None),
        };
        let (sqrt_price, liquidity) = (turn.place.sqrt_price, turn.place.liquidity);
        let last = if exact_in {
            let left = amount - turn.taken;
            self.last_in(sqrt_price, liquidity, turn.rate, fee_on, left)
                .and_then(|(paid, fee)| Some((turn.paid.checked_add(paid)?, fee)))
        } else {
            let owed = amount - turn.paid;
            last_turn_out(owed, turn.rate, liquidity, sqrt_price, self.a_to_b).and_then(
                |(input, fee)| {
                    let taken = turn.taken.checked_add(input)?.checked_add(fee)?;
                    Some((taken, fee))
                },
            )
        };
        let last = last.and_then(|(amount, fee)| {
            Some(Asked::Ends {
                amount,
                fee: turn.fee().checked_add(fee)?,
                turns: u32::from(turn.turns) + 1,
            })
        });
        // A turn with no answer here is the loop's to refuse.
        last.unwrap_or_else(|| resumed(&turn, exact_in))
    }

    /// What the turn an exact input ends in pays, and its fee.
    #[inline]
    fn last_in(
        &self,
        sqrt_price: u128,
        liquidity: u128,
        rate: u32,
        fee_on: FeeOn,
        left: u64,
    ) -> Option<(u64, u64)> {
        match fee_on {
            FeeOn::Input => last_turn_in(left, rate, liquidity, sqrt_price, self.a_to_b),
            FeeOn::Output => {
                // The turn takes all that is left, whatever the price it
                // lands on is worth.
                let (gross, _) = last_turn_in(left, 0, liquidity, sqrt_price, self.a_to_b)?;
                let fee = charged_out(gross, rate)?;
                Some((gross.checked_sub(fee)?, fee))
            }
        }
    }
}

/// The walk taken up before `turn`.
fn resumed(turn: &Turn, exact_in: bool) -> Asked {
    let (gone, calculated) = if exact_in {
        (turn.taken, turn.paid)
    } else {
        (turn.paid, turn.taken)
    };
    Asked::On(Some(Resumed {
        place: turn.place,
        stops: turn.stops,
        turns: u32::from(turn.turns),
        gone,
        calculated,
        fee: turn.fee(),
    }))
}

/// **A list of at most `N`**, in place.
#[derive(Debug, Clone)]
pub struct List<T, const N: usize> {
    of: [T; N],
    len: usize,
}

impl<T: Copy, const N: usize> List<T, N> {
    /// Empty; `none` is what its room holds.
    pub fn new(none: T) -> Self {
        List {
            of: [none; N],
            len: 0,
        }
    }

    /// `false` where it is full.
    pub fn push(&mut self, one: T) -> bool {
        match self.of.get_mut(self.len) {
            Some(place) => {
                *place = one;
                self.len += 1;
                true
            }
            None => false,
        }
    }

    pub fn all(&self) -> &[T] {
        &self.of[..self.len]
    }

    pub fn all_mut(&mut self) -> &mut [T] {
        &mut self.of[..self.len]
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }
}

/// **The prices of ticks worked out already**, for walks that come to the
/// same ones in the same order: the next asked for is mostly the one after
/// the last. Past the room there is, one is worked out each time.
#[derive(Debug, Clone)]
pub struct Prices {
    known: List<(i32, u128), FAR>,
    next: usize,
}

impl Prices {
    pub fn new() -> Prices {
        Prices {
            known: List::new((0, 0)),
            next: 0,
        }
    }

    /// `price` of `tick`, worked out once.
    pub fn of(&mut self, tick: i32, price: impl FnOnce(i32) -> Option<u128>) -> Option<u128> {
        let known = self.known.all();
        let is = |at: &usize| known.get(*at).is_some_and(|(known, _)| *known == tick);
        let at = Some(self.next).filter(is);
        if let Some(at) = at.or_else(|| (0..known.len()).find(is)) {
            self.next = at + 1;
            return Some(known[at].1);
        }
        let price = price(tick)?;
        self.known.push((tick, price));
        self.next = self.known.all().len();
        Some(price)
    }
}

impl Default for Prices {
    fn default() -> Prices {
        Prices::new()
    }
}

/// A walk's start and its marks.
type Turns = List<Turn, MARKS>;

/// A turn crossed whole, and what it takes and pays, fees apart.
#[derive(Debug, Clone, Copy)]
struct Whole {
    at: Place,
    to: u128,
    amounts: Option<(u64, u64)>,
}

/// The most lines of a pool's walks.
pub const LINES: usize = 2 * LANES * (MARKS.div_ceil(8) + MARKS);

/// A place among a pool's lines, or a count of them.
fn place(at: usize) -> u8 {
    at as u8
}

const _: () = assert!(LINES <= u8::MAX as usize);

/// **The walks of a pool being laid**, in place.
pub struct Builder {
    fee_on: [FeeOn; 2],
    paths: Paths,
    lines: List<Line, LINES>,
    /// The walks laid one way, by lane, what comes past each, and how many
    /// arrays it comes to.
    walks: [Turns; LANES],
    ends: [(Then, usize); LANES],
    /// The turns a way's walks made, for those of other lanes.
    made: List<Whole, FAR>,
}

/// **A turn the loop would make, crossed whole.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Crossed {
    pub rate: u32,
    /// The price it ends at.
    pub to: u128,
    /// Where the walk is after it.
    pub next: Place,
}

/// **One walk being laid.**
pub struct Layer<'a> {
    a_to_b: bool,
    fee_on: FeeOn,
    /// Its start and its marks, and where it is.
    walk: &'a mut Turns,
    now: Turn,
    then: Then,
    /// The arrays the walk has come to, as the venue counts them, and
    /// those a turn laid comes to.
    arrays: usize,
    reached: usize,
    /// The turns the first of the way's walks made, and how far into them.
    made: &'a mut List<Whole, FAR>,
    along: usize,
    /// None of the way was laid before it.
    first: bool,
}

impl Layer<'_> {
    /// The arrays of ticks the walk has come to.
    pub fn arrays(&self) -> usize {
        self.arrays
    }

    /// The walk comes to another array of ticks.
    pub fn array(&mut self) {
        self.arrays += 1;
    }

    /// The last mark, where the walk is at it.
    fn mark(&mut self) -> Option<&mut Turn> {
        let turns = self.now.turns;
        let last = self.walk.all_mut().last_mut();
        last.filter(|last| last.turns == turns)
    }

    /// A tick crossed, by the turns laid since the last.
    pub fn stop(&mut self) {
        self.now.stops += 1;
        if let Some(mark) = self.mark() {
            mark.stops += 1;
        }
    }

    /// What a turn from `at` to `to` takes and pays, fees apart: of the
    /// way's walk laid first, or worked out.
    fn amounts(&mut self, at: &Place, to: u128) -> Option<(u64, u64)> {
        // The first walk laid made its turns in the order of their prices,
        // which is this one's: those the walk is past say nothing more.
        let ordered = self.made.all();
        while let Some(whole) = ordered.get(self.along) {
            let price = whole.at.sqrt_price;
            if self.is_past(price, at.sqrt_price) {
                self.along += 1;
                continue;
            }
            if price != at.sqrt_price {
                break;
            }
            if whole.at.liquidity == at.liquidity && whole.to == to {
                return whole.amounts;
            }
            self.along += 1;
        }
        let amounts = whole_turn(at.liquidity, at.sqrt_price, to, self.a_to_b);
        if self.first {
            self.made.push(Whole {
                at: *at,
                to,
                amounts,
            });
            self.along = self.made.all().len();
        }
        amounts
    }

    /// Whether a walk at `now` is past `price`.
    fn is_past(&self, price: u128, now: u128) -> bool {
        if self.a_to_b {
            price > now
        } else {
            price < now
        }
    }

    /// **Lays one turn of the loop**, where an amount can cross it. `false`
    /// where none is laid: no amount does, or not every one, or there are
    /// [`FAR`]. A rate of the whole, which the loop fails at, is the
    /// venue's not to hand.
    pub fn cross(&mut self, crossed: &Crossed) -> bool {
        if usize::from(self.now.turns) >= FAR {
            return false;
        }
        let at = self.now.place;
        let amounts = self.amounts(&at, crossed.to);
        self.now.rate = crossed.rate;
        if let Some(mark) = self.mark() {
            mark.rate = crossed.rate;
        }
        let next = amounts.and_then(|(input, output)| self.now.after(input, output, self.fee_on));
        let Some(next) = next else {
            let input = match amounts {
                Some((input, _)) => Some(input),
                None => turn_input(at.liquidity, at.sqrt_price, crossed.to, self.a_to_b),
            };
            // Past every amount, the walk ends inside it.
            let takes = |input| self.now.after(input, 0, self.fee_on);
            if input.and_then(takes).is_none() {
                self.then = Then::Open;
                self.reached = self.arrays;
            }
            return false;
        };
        self.reached = self.arrays;
        self.now = Turn {
            place: crossed.next,
            turns: next.turns + 1,
            rate: 0,
            ..next
        };
        let turns = usize::from(self.now.turns);
        if turns <= MOST || (turns - MOST).is_multiple_of(STRIDE) {
            self.walk.push(self.now);
        }
        true
    }
}

impl Builder {
    /// Nothing laid, of a pool whose fees come from `fee_on`, down first.
    pub fn new(fee_on: [FeeOn; 2]) -> Self {
        Builder {
            fee_on,
            paths: Paths::default(),
            lines: List::new(Line::EMPTY),
            walks: [(); LANES].map(|()| List::new(Turn::NONE)),
            ends: [(Then::Loop, 0); LANES],
            made: List::new(Whole {
                at: Turn::NONE.place,
                to: 0,
                amounts: None,
            }),
        }
    }

    /// **Lays the walk that starts at `start`**, one way in `lane`: `turns`
    /// takes it from turn to turn ([`Layer::cross`]), and answers whether
    /// the walk has its end after the last one laid. Nothing is laid of a
    /// swap that does not start. [`Builder::way`] ends the way.
    pub fn lay(
        &mut self,
        a_to_b: bool,
        lane: usize,
        start: Option<Place>,
        turns: impl FnOnce(&mut Layer<'_>) -> bool,
    ) {
        let Some(walk) = self.walks.get_mut(lane) else {
            return;
        };
        walk.clear();
        let Some(start) = start else {
            return;
        };
        walk.push(Turn::at(start));
        let mut layer = Layer {
            a_to_b,
            fee_on: self.fee_on[usize::from(!a_to_b)],
            walk,
            now: Turn::at(start),
            then: Then::Loop,
            arrays: 0,
            reached: 0,
            first: self.made.all().is_empty(),
            made: &mut self.made,
            along: 0,
        };
        if turns(&mut layer) {
            layer.then = Then::Over;
            layer.reached = layer.arrays;
        }
        // Where the walk is, past the last mark.
        if layer.mark().is_none() {
            let now = layer.now;
            layer.walk.push(now);
        }
        self.ends[lane] = (layer.then, layer.reached);
    }

    /// **The walks laid one way are its**: written, the longest first, and
    /// of the others what they do not have in common with it.
    pub fn way(&mut self, a_to_b: bool) {
        let longest = (0..LANES).max_by_key(|at| self.walks[*at].all().len());
        let Some(longest) = longest.filter(|at| !self.walks[*at].all().is_empty()) else {
            return;
        };
        // The sums of each, then the turns.
        let mut paths = [Path::default(); LANES];
        for (lane, walk) in self.walks.iter().enumerate() {
            let (walk, (then, arrays)) = (walk.all(), self.ends[lane]);
            let marks = walk.len().saturating_sub(1);
            paths[lane] = Path {
                // All there is, in a turn no amount crosses.
                first_takes: walk.get(1).map_or(u64::MAX, |next| next.taken),
                first_rate: walk.first().map_or(0, |turn| turn.rate),
                laid: marks > 0 || (walk.len() == 1 && then == Then::Open),
                then,
                marks: place(marks),
                arrays: place(arrays),
                sums: place(self.lines.len),
                ..Path::default()
            };
            for sums in sums(walk) {
                self.lines.push(sums);
            }
        }
        let first = self.lines.len;
        let of = self.walks[longest].all();
        for turn in of {
            self.lines.push(turn.line(longest));
        }
        for (lane, walk) in self.walks.iter().enumerate() {
            let walk = walk.all();
            let alike = of.iter().zip(walk).take_while(|(a, b)| a.alike(b)).count();
            paths[lane].first = place(first);
            paths[lane].shared = place(alike);
            paths[lane].rest = place(self.lines.len);
            if lane != longest {
                for (at, turn) in walk.iter().enumerate() {
                    if at < alike {
                        self.lines.of[first + at].rate(lane, turn.rate);
                    } else {
                        self.lines.push(turn.line(lane));
                    }
                }
            }
        }
        self.paths.0[usize::from(!a_to_b)] = paths;
        for walk in &mut self.walks {
            walk.clear();
        }
        self.made.clear();
    }

    /// The walks laid, and their lines.
    pub fn done(&self) -> (Paths, &[Line]) {
        (self.paths, self.lines.all())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::u256::tests::Xorshift;

    /// A walk drawn: up to thirty turns, some of them taking nothing or
    /// paying nothing, its sums up to what a u64 holds.
    fn drawn(x: &mut Xorshift) -> Vec<Turn> {
        let mut walk = vec![Turn::at(Place {
            sqrt_price: x.u128() >> 32,
            liquidity: x.u128(),
            tick: 0,
            mark: 0,
        })];
        let fee_on = [FeeOn::Input, FeeOn::Output][(x.next() % 2) as usize];
        for at in 0..x.next() % 30 {
            let last = walk.last_mut().unwrap();
            last.rate = (x.next() % 1_000_000) as u32;
            let small = |x: &mut Xorshift| match x.next() % 4 {
                0 => 0,
                _ => x.next() >> (x.next() % 64),
            };
            let (input, paid) = (small(x), small(x));
            let Some(next) = last.after(input, paid, fee_on) else {
                break;
            };
            walk.push(Turn {
                place: Place {
                    sqrt_price: x.u128() >> 32,
                    liquidity: x.sized_u128(),
                    tick: (x.next() % (1 << 20)) as i32 - (1 << 19),
                    mark: x.next() as i32,
                },
                rate: 0,
                turns: x.next() as u16,
                stops: at as u16 | (x.next() % 4_096) as u16,
                ..next
            });
        }
        walk
    }

    /// The lines of `walk`, the first `shared` of its turns apart from the
    /// others and beside another walk's rates.
    fn lines(walk: &[Turn], lane: usize, shared: usize, x: &mut Xorshift) -> [Vec<Line>; 3] {
        let mut first: Vec<Line> = walk[..shared].iter().map(|t| t.line(lane)).collect();
        for line in &mut first {
            line.rate((lane + 1) % LANES, (x.next() % 1_000_001) as u32);
        }
        let rest = walk[shared..].iter().map(|t| t.line(lane)).collect();
        [sums(walk).collect(), first, rest]
    }

    /// **Where an amount ends is before the first mark whose sum is not
    /// under it**: at every sum, one under and one over it, and at amounts drawn,
    /// in and out, whatever lines the walk shares.
    #[test]
    fn an_amount_ends_in_the_first_turn_whose_sum_is_not_under_it() {
        let mut x = Xorshift(0x1A1D_0000_0000_0001);
        let mut ends = [0u32; 4];
        for _ in 0..4_000 {
            let walk = drawn(&mut x);
            let marks = walk.len() - 1;
            let lane = (x.next() % LANES as u64) as usize;
            let shared = (x.next() % walk.len() as u64) as usize + 1;
            let [sums, first, rest] = lines(&walk, lane, shared, &mut x);
            let laid = Laid {
                sums: &sums,
                first: &first,
                rest: &rest,
                marks,
                lane,
            };
            for (at, turn) in walk.iter().enumerate() {
                assert_eq!(laid.turn(at), Some(*turn));
            }
            assert_eq!(laid.turn(walk.len()), None);
            let mut amounts = vec![1, u64::MAX, u64::MAX - 1];
            for turn in &walk {
                for sum in [turn.taken, turn.paid] {
                    amounts.extend([sum.saturating_sub(1), sum, sum.saturating_add(1)]);
                }
            }
            amounts.extend((0..8).map(|_| x.next() >> (x.next() % 64)));
            for amount in amounts.into_iter().filter(|amount| *amount > 0) {
                for exact_in in [true, false] {
                    let of = |turn: &Turn| if exact_in { turn.taken } else { turn.paid };
                    let crossed = walk[1..].iter().take_while(|t| of(t) < amount).count();
                    let want = match walk.get(crossed + 1) {
                        None => Ends::Past(walk[marks]),
                        Some(_) if crossed >= MOST => Ends::From(walk[crossed]),
                        Some(next) if of(next) == amount => Ends::With(*next),
                        Some(_) => Ends::In(walk[crossed]),
                    };
                    let got = if exact_in {
                        laid.input(amount)
                    } else {
                        laid.output(amount)
                    };
                    assert_eq!(got, Some(want), "{amount} {exact_in} {walk:?}");
                    ends[match want {
                        Ends::With(_) => 0,
                        Ends::In(_) => 1,
                        Ends::From(_) => 2,
                        Ends::Past(_) => 3,
                    }] += 1;
                }
            }
        }
        assert!(ends.iter().all(|n| *n > 10_000), "{ends:?}");
    }

    /// A sum past a u64 is none, and so is a rate of the whole; the fee is
    /// the quotient rounded up, where the product is past a u64 too.
    #[test]
    fn a_turn_adds_up_or_is_none() {
        let at = |taken: u64, input: u64, paid: u64, rate: u32| Turn {
            taken,
            input,
            paid,
            rate,
            ..Turn::NONE
        };
        let on_input = |turn: Turn, input, output| turn.after(input, output, FeeOn::Input);
        let on_output = |turn: Turn, input, output| turn.after(input, output, FeeOn::Output);
        assert_eq!(
            on_input(at(10, 9, 7, 3_000), 1_000, 5),
            Some(at(10 + 1_004, 1_009, 12, 3_000))
        );
        for rate in [1_000_000, 1_000_001] {
            assert_eq!(on_input(at(0, 0, 0, rate), 1, 1), None);
            assert_eq!(on_output(at(0, 0, 0, rate), 1, 1), None);
        }
        assert_eq!(on_input(at(u64::MAX - 4, 0, 0, 0), 5, 0), None);
        assert!(on_input(at(u64::MAX - 5, 0, 0, 0), 5, 0).is_some());
        assert_eq!(on_input(at(0, 0, u64::MAX, 0), 0, 1), None);
        assert_eq!(on_input(at(0, 0, 0, 500_000), u64::MAX / 2 + 1, 0), None);
        // The fee out of the output, more of it than goes in: the turn
        // takes what goes in, and the fees are what they add up to.
        let next = on_output(at(0, 0, 0, 3_000), 10, 1_000_001).unwrap();
        assert_eq!((next.taken, next.paid, next.fee()), (10, 997_000, 3_001));
        let next = on_output(next, 1, 2_000_000).unwrap();
        assert_eq!((next.taken, next.paid), (11, 997_000 + 1_994_000));
        assert_eq!(next.fee(), 9_001);
        let full = at(0, 1, 0, 500_000);
        assert_eq!(full.fee(), u64::MAX);
        assert_eq!(on_output(full, 1, 2), None);
        let mut x = Xorshift(0x1A1D_0000_0000_0002);
        for _ in 0..200_000 {
            let (input, rate) = (x.next() >> (x.next() % 64), (x.next() % 1_000_000) as u32);
            let product = u128::from(input) * u128::from(rate);
            let want = product.div_ceil(u128::from(1_000_000 - rate));
            assert_eq!(charged(input, rate), u64::try_from(want).ok());
            let want = product.div_ceil(1_000_000);
            assert_eq!(charged_out(input, rate), u64::try_from(want).ok());
        }
    }

    /// **The next atom trades in the first turn that takes any**: past a
    /// range without liquidity, in one that takes a single atom; in the
    /// turn no amount crosses; nowhere in a walk that ends, and past the
    /// turns laid the loop says.
    #[test]
    fn the_next_atom_trades_in_the_first_turn_that_takes_any() {
        const ONE: u128 = 1 << 64;
        let place = |price: u128, liquidity: u128| Place {
            sqrt_price: price,
            liquidity,
            tick: 0,
            mark: 0,
        };
        // A walk up from `ONE`: the prices its turns end at, and the
        // liquidity of each turn, the first one's first.
        let next = |turns: &[(u128, u128)], over: bool| {
            let mut builder = Builder::new([FeeOn::Input; 2]);
            let first = place(ONE, turns[0].1);
            builder.lay(false, 0, Some(first), |layer| {
                let all = turns.iter().enumerate().all(|(at, (to, _))| {
                    let after = turns.get(at + 1).map_or(0, |turn| turn.1);
                    layer.cross(&Crossed {
                        rate: 10 * u32::from(at == 0),
                        to: *to,
                        next: place(*to, after),
                    })
                });
                all && over
            });
            builder.way(false);
            let (paths, lines) = builder.done();
            paths.walk(lines, false, 0).map(|walk| walk.next(ONE))
        };
        let at = |sqrt_price: u128, rate: u32| Some(Next::At { sqrt_price, rate });
        assert_eq!(next(&[(ONE + 9, 1 << 70)], true), at(ONE, 10));
        // One atom, rounded up, and nothing out.
        assert_eq!(next(&[(ONE + 9, 0), (ONE + 10, 1)], true), at(ONE + 9, 0));
        assert_eq!(next(&[(ONE, 7), (ONE + 1, 1)], true), at(ONE, 0));
        let nowhere = [(ONE + 9, 0), (ONE + 10, 0)];
        assert_eq!(next(&nowhere, true), Some(Next::NoDepth));
        assert_eq!(next(&nowhere, false), Some(Next::On));
        // Among the turns between two marks, the loop's to say which: after
        // thirteen without liquidity, the one that takes some is the last.
        let mut late: Vec<(u128, u128)> = (1..=13).map(|at| (ONE + at, 0)).collect();
        late.push((ONE + 20, 1 << 70));
        assert_eq!(next(&late, true), Some(Next::On));
        assert_eq!(next(&late[..12], true), Some(Next::NoDepth));
        late.drain(..2);
        assert_eq!(next(&late, true), at(ONE + 13, 0));
        // A turn past every amount, the first or the second.
        let far = ONE << 30;
        assert_eq!(next(&[(far, 1 << 100)], false), at(ONE, 10));
        assert_eq!(
            next(&[(ONE + 9, 0), (far, 1 << 100)], false),
            at(ONE + 9, 0)
        );
    }

    /// **A walk is marked at each of its first turns, then at every
    /// [`STRIDE`]th, and at its end**: the marks of walks of every length,
    /// the turns and the ticks before each, what is past the last, and an
    /// amount of every turn's: in its turn while they are marked one by
    /// one, then from the mark before it; a turn that takes nothing.
    #[test]
    fn a_walk_is_marked_at_its_first_turns_and_then_at_every_stride() {
        const ONE: u128 = 1 << 64;
        let (liquidity, step) = (1u128 << 70, 1u128 << 50);
        for turns in [1usize, 11, 12, 13, 19, 20, 21, 27, 28, 29, 35, 36, 37, 100] {
            // Each takes and pays the same but for what rounds; the tenth
            // and the thirtieth are of no length.
            let to = |at: usize| {
                let flat = usize::from(at >= 10) + usize::from(at >= 30);
                ONE + step * (at + 1 - flat) as u128
            };
            let mut builder = Builder::new([FeeOn::Input; 2]);
            let place = |sqrt_price: u128, tick: usize| Place {
                sqrt_price,
                liquidity,
                tick: tick as i32,
                mark: -(tick as i32),
            };
            builder.lay(false, 1, Some(place(ONE, 0)), |layer| {
                layer.array();
                (0..turns).all(|at| {
                    let crossed = layer.cross(&Crossed {
                        rate: 3_000,
                        to: to(at),
                        next: place(to(at), at + 1),
                    });
                    if crossed && at % 3 == 0 {
                        layer.stop();
                    }
                    crossed
                })
            });
            builder.way(false);
            let (paths, lines) = builder.done();
            let walk = paths.walk(lines, false, 1).unwrap();
            let laid = walk.turns().unwrap();
            let last = turns.min(FAR);
            let mut want: Vec<usize> = (0..=last.min(MOST)).collect();
            want.extend((MOST + STRIDE..=last).step_by(STRIDE));
            if want.last() != Some(&last) {
                want.push(last);
            }
            assert_eq!(laid.marks + 1, want.len(), "{turns}");
            let mut sums = vec![Turn::at(place(ONE, 0))];
            for at in 0..last {
                let from = if at == 0 { ONE } else { to(at - 1) };
                let (input, paid) = whole_turn(liquidity, from, to(at), false).unwrap();
                let before = Turn {
                    rate: 3_000,
                    ..sums[at]
                };
                sums.push(Turn {
                    place: place(to(at), at + 1),
                    turns: at as u16 + 1,
                    stops: (at / 3) as u16 + 1,
                    rate: 0,
                    ..before.after(input, paid, FeeOn::Input).unwrap()
                });
            }
            for (at, turn) in want.iter().enumerate() {
                let got = Turn {
                    rate: 0,
                    ..laid.turn(at).unwrap()
                };
                assert_eq!(got, sums[*turn], "{turns} {at}");
            }
            let then = if turns > FAR { Then::Loop } else { Then::Over };
            assert_eq!((walk.then(), walk.arrays()), (then, 1), "{turns}");
            for at in 0..last {
                let (from, to) = (&sums[at], &sums[at + 1]);
                for amount in [from.taken + 1, to.taken - to.taken.min(1), to.taken] {
                    if amount <= from.taken || amount > to.taken {
                        continue;
                    }
                    match walk.ask((ONE, liquidity), FeeOn::Input, true, amount) {
                        Asked::Ends { turns, .. } => {
                            assert!(at < MOST);
                            assert_eq!(turns as usize, at + 1);
                        }
                        Asked::On(Some(from)) => {
                            assert!(at >= MOST);
                            let mark = want.iter().rev().find(|mark| **mark <= at).unwrap();
                            assert_eq!(from.turns as usize, *mark);
                            assert_eq!(from.gone, sums[*mark].taken);
                            assert_eq!(from.place, sums[*mark].place);
                        }
                        other => panic!("{turns} {at} {amount}: {other:?}"),
                    }
                }
            }
            let past = sums[last].taken + 1;
            let past = walk.ask((ONE, liquidity), FeeOn::Input, true, past);
            assert_eq!(past == Asked::NoDepth, turns <= FAR, "{turns} {past:?}");
        }
    }

    /// **A price is its tick's**, kept or worked out: ticks asked out of the
    /// order they were first asked in, and twice, and more of them than
    /// are kept; one with no price has none.
    #[test]
    fn a_price_is_its_ticks() {
        let price = |tick: i32| (tick >= 0).then(|| 1_000 + tick as u128);
        let mut prices = Prices::new();
        for tick in [1, 2, 5, 1, 1, 5, 2, 5, 3, 2, -1, 1] {
            assert_eq!(prices.of(tick, price), price(tick), "{tick}");
        }
        for tick in (0..2 * FAR as i32).chain([3, 3, 9, 8]) {
            assert_eq!(prices.of(tick, price), price(tick), "{tick}");
        }
    }
}
