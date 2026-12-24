//! **How a venue's quotes stood to its fills** ([`Before`]): on the build
//! before, what a new one is held to; and on the new one, what it shows.
//!
//! A build comes back only if it is priced as well as the one before was.
//! Of each side of the trades it is kept how far the quotes were over what
//! the program paid, and how far under, in millionths of it. On the new
//! build:
//!
//! - **a gap the venue did not have is a wrong price** ([`Before::wrong`]):
//!   one of a basis point or more, of a size ([`EDGES`]) that fewer than
//!   one fill in [`RARE`] had. Where nothing is known of the venue no gap
//!   is its own. It is passed over only where it is about as rare on the
//!   new build, which takes some hundred fills to say, and under five
//!   basis points;
//! - **on average the quotes are no further off** than they were, but for
//!   [`OVER_PPM`] over what is paid, [`UNDER_PPM`] under it, and what the
//!   chance of the fills seen makes of either ([`Before::worse`]). A quote
//!   over what is paid is the trader's loss;
//! - **what no quote is read of hides nothing** ([`Before::unread_by`]):
//!   the trades the module prices none of are no more of them than before.

/// The sizes a gap is told by, in millionths: from a basis point up.
const EDGES: [u64; 9] = [100, 200, 300, 500, 1_000, 2_000, 3_000, 5_000, 10_000];

/// One fill in this many is no habit of a venue; nor are fewer than
/// [`HABIT`] of them, whatever their share.
pub const RARE: u64 = 1_000;
const HABIT: u64 = 3;

/// **What a build may be off by more than the one before**, on average, in
/// millionths: a quote over what is paid, and one under it.
pub const OVER_PPM: u64 = 10;
pub const UNDER_PPM: u64 = 100;

/// How many standard errors an average may be past that by chance.
const CHANCE: u64 = 4;

/// The size, by its place in [`EDGES`], from which no gap is passed over
/// for its rareness: five basis points.
const LARGE: usize = 3;

/// Of a thousand trades, how many more than before may be read by no quote,
/// and no more than half of those that were read; and how many at all,
/// where nothing is known of before.
const UNREAD_MORE: u64 = 200;
const UNREAD_MOST: u64 = 500;

/// The trades under which their share is not known.
const KNOWN: u64 = 100;

/// The fills of a side past which what came first counts half: the newest
/// say how the venue is priced.
const WINDOW: u64 = 16_384;

/// The same of the last fills of a new build: one that begins to price
/// otherwise is told by its next few.
const LATELY: u64 = 1_024;

/// **`quoted` over what was paid**, `real`, in millionths of it; under it,
/// less than nothing.
pub fn gap(quoted: u64, real: u64) -> i64 {
    let off = (i128::from(quoted) - i128::from(real)) * 1_000_000 / i128::from(real.max(1));
    i64::try_from(off).unwrap_or(if off > 0 { i64::MAX } else { i64::MIN })
}

/// The place in [`EDGES`] of the size of `gap`; `None` under them all.
fn size(gap: i64) -> Option<usize> {
    EDGES.iter().rposition(|edge| gap.unsigned_abs() >= *edge)
}

/// The place of a gap's way in [`Side::ways`].
fn way(gap: i64) -> usize {
    usize::from(gap < 0)
}

/// One way the quotes of a side are off: over what is paid, or under it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Way {
    /// The gaps' sum, and that of their squares.
    sum: u64,
    squares: u64,
    /// The fills of each size of gap.
    sizes: [u64; EDGES.len()],
}

impl Way {
    /// The fills off by a gap of `size` or more.
    fn from(&self, size: usize) -> u64 {
        self.sizes[size..].iter().sum()
    }
}

/// One side's fills.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Side {
    fills: u64,
    /// Over what was paid, and under it.
    ways: [Way; 2],
}

impl Side {
    fn add(&mut self, gap: i64, window: u64) {
        if self.fills >= window {
            self.fills /= 2;
            for way in &mut self.ways {
                way.sum /= 2;
                way.squares /= 2;
                way.sizes = way.sizes.map(|n| n / 2);
            }
        }
        self.fills += 1;
        let of = &mut self.ways[way(gap)];
        // No fill of a venue served is off by more than its bar.
        let off = gap.unsigned_abs().min(1_000_000);
        of.sum += off;
        of.squares += off * off;
        if let Some(size) = size(gap) {
            of.sizes[size] += 1;
        }
    }

    /// What the quotes were off by `way` on average, and the square of what
    /// that is off by, by chance.
    fn mean(&self, way: usize) -> (u64, u64) {
        let (fills, way) = (self.fills.max(1), &self.ways[way]);
        let mean = way.sum / fills;
        let spread = (way.squares / fills).saturating_sub(mean * mean);
        (mean, spread / fills)
    }
}

/// The trades read, and those the module prices none of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Reads {
    read: u64,
    unread: u64,
}

impl Reads {
    fn add(&mut self, read: bool) {
        if self.read + self.unread >= WINDOW {
            self.read /= 2;
            self.unread /= 2;
        }
        self.read += u64::from(read);
        self.unread += u64::from(!read);
    }

    fn all(&self) -> u64 {
        self.read + self.unread
    }

    /// Of a thousand trades, those not read; and what that may be off by,
    /// by the chance of the trades seen.
    fn share(&self) -> (u64, u64) {
        let share = self.unread * 1_000 / self.all().max(1);
        let chance = (share * (1_000 - share) / self.all().max(1)).isqrt();
        (share, 2 * chance)
    }
}

/// **How the quotes of a venue stood to its fills on one build**: sells,
/// then buys; and what was read of each, and of both with the trades no
/// side is known of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Before {
    sides: [Side; 2],
    reads: [Reads; 3],
}

impl Before {
    /// A trade of `side`, where it is known, and whether its quote was
    /// read.
    pub fn seen(&mut self, side: Option<usize>, read: bool) {
        self.reads[2].add(read);
        if let Some(side) = side {
            self.reads[side].add(read);
        }
    }

    /// A fill that shows its price, the quote off by `gap`.
    pub fn fill(&mut self, side: usize, gap: i64) {
        self.sides[side].add(gap, WINDOW);
    }

    /// The same, where the last fills alone are kept.
    pub fn fill_lately(&mut self, side: usize, gap: i64) {
        self.sides[side].add(gap, LATELY);
    }

    /// Whether `gap` is one the venue has on this build, or under a basis
    /// point.
    pub fn has(&self, side: usize, gap: i64) -> bool {
        let Some(size) = size(gap) else {
            return true;
        };
        let side = &self.sides[side];
        let of = side.ways[way(gap)].from(size);
        of >= HABIT && of * RARE > side.fills
    }

    /// Whether it has any: more fills say what its quotes are off by.
    pub fn has_any(&self) -> bool {
        (0..2).any(|side| {
            let first = i64::try_from(EDGES[0]).unwrap_or(i64::MAX);
            self.has(side, first) || self.has(side, -first)
        })
    }

    /// **Whether a quote off by `gap` on the new build is a wrong price**,
    /// `now` what its last fills showed, this one among them: a gap the
    /// venue had not, and a large one or more often now than [`HABIT`] times
    /// in [`RARE`].
    pub fn wrong(&self, now: &Before, side: usize, gap: i64) -> bool {
        let Some(size) = size(gap).filter(|_| !self.has(side, gap)) else {
            return false;
        };
        let now = &now.sides[side];
        size >= LARGE || now.ways[way(gap)].from(size) * RARE > HABIT * now.fills
    }

    /// **What `now` is priced worse by than this** on average; `None` where
    /// it is not.
    pub fn worse(&self, now: &Before) -> Option<String> {
        for (at, name) in ["sells", "buys"].into_iter().enumerate() {
            for (way, more, said) in [(0, OVER_PPM, "over"), (1, UNDER_PPM, "under")] {
                let (was, of_was) = self.sides[at].mean(way);
                let (is, of_is) = now.sides[at].mean(way);
                if is > was + more + CHANCE * (of_was + of_is).isqrt() {
                    return Some(format!(
                        "its {name} are quoted {is} millionths {said} what they pay on average, \
                         and were {was} on the build before"
                    ));
                }
            }
        }
        None
    }

    /// **The trades of `now` no price is read of**, where they are not sure
    /// to be no more of them than they may; and whether they are sure to be
    /// more, with enough of them to say so.
    pub fn unread_by(&self, now: &Before) -> Option<(String, bool)> {
        for (at, name) in ["sells", "buys", "trades"].into_iter().enumerate() {
            let known = Some(&self.reads[at]).filter(|was| was.all() >= KNOWN);
            let was = known.map(|was| was.share().0);
            let most = was.map_or(UNREAD_MOST, |was| was + UNREAD_MORE.min((1_000 - was) / 2));
            let of = &now.reads[at];
            let (is, chance) = of.share();
            if of.unread > 0 && is + chance > most {
                let was = was.map_or("not known".to_string(), |was| was.to_string());
                let why = format!(
                    "of a thousand of its {name} no price is read of {is}, which could hide \
                     what the build charges; on the build before it was {was}"
                );
                return Some((why, of.all() >= KNOWN && is > most + chance));
            }
        }
        None
    }

    /// Whether nothing is known of how the venue is priced.
    pub fn is_unknown(&self) -> bool {
        *self == Before::default()
    }

    /// Every number of it, in order.
    fn numbers(&mut self) -> Vec<&mut u64> {
        let mut all = Vec::new();
        for reads in &mut self.reads {
            all.extend([&mut reads.read, &mut reads.unread]);
        }
        for side in &mut self.sides {
            all.push(&mut side.fills);
            for way in &mut side.ways {
                all.extend([&mut way.sum, &mut way.squares]);
                all.extend(&mut way.sizes);
            }
        }
        all
    }

    /// As the file of what was proved holds it: its numbers, by commas.
    pub fn text(mut self) -> String {
        let said: Vec<String> = (self.numbers().iter()).map(|n| n.to_string()).collect();
        said.join(",")
    }

    /// What [`Before::text`] wrote; a number no count comes to is none.
    pub fn parse(text: &str) -> Option<Before> {
        let mut of = Before::default();
        let mut said = text.split(',');
        for number in of.numbers() {
            *number = said.next()?.parse().ok().filter(|n| *n < 1 << 60)?;
        }
        let few = of.sides.iter().all(|side| side.fills <= WINDOW)
            && (of.reads.iter()).all(|r| r.read.max(r.unread) <= WINDOW)
            && (of.sides.iter().flat_map(|side| side.ways))
                .all(|way| way.sizes.iter().all(|n| *n <= WINDOW));
        (said.next().is_none() && few).then_some(of)
    }
}
