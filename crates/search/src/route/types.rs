//! What a search is asked and what it answers: the types every part of
//! the engine and every caller speak.

use std::fmt;
use std::ops::{Deref, DerefMut};
use std::time::Instant;

use dad_tx::exact_out::ExactOutRoute;
use dad_venue::{Address, Mode, Refusal, Walk};

use crate::guard;
use crate::market::{Looked, PoolId, VenueIx};

/// **A list of at most `N` values, held in place**: what an answer carries
/// its routes, steps, refusals and declines in, so that an answer is one
/// value and costs no allocation.
///
/// Its places past its length hold `T::default()`, which nothing reads: a
/// list is read as the slice of its values ([`Deref`]), and two lists are
/// equal where those are.
#[derive(Clone, Copy)]
pub struct Fixed<T, const N: usize> {
    len: usize,
    items: [T; N],
}

impl<T: Default, const N: usize> Fixed<T, N> {
    /// The most values the list holds.
    pub const CAPACITY: usize = N;

    pub fn new() -> Fixed<T, N> {
        Fixed {
            len: 0,
            items: std::array::from_fn(|_| T::default()),
        }
    }

    /// Adds `value` at the end, or gives it back where the list is full.
    pub fn push(&mut self, value: T) -> Result<(), T> {
        match self.items.get_mut(self.len) {
            Some(place) => {
                *place = value;
                self.len += 1;
                Ok(())
            }
            None => Err(value),
        }
    }

    /// Takes the last value out.
    pub fn pop(&mut self) -> Option<T> {
        let last = self.len.checked_sub(1)?;
        self.len = last;
        self.items.get_mut(last).map(std::mem::take)
    }

    /// Keeps the first `len` values and lets the others go.
    pub fn truncate(&mut self, len: usize) {
        while self.len > len {
            self.pop();
        }
    }

    pub fn clear(&mut self) {
        self.truncate(0);
    }

    pub fn is_full(&self) -> bool {
        self.len == N
    }
}

impl<T: Default, const N: usize> Default for Fixed<T, N> {
    fn default() -> Fixed<T, N> {
        Fixed::new()
    }
}

impl<T, const N: usize> Deref for Fixed<T, N> {
    type Target = [T];

    fn deref(&self) -> &[T] {
        &self.items[..self.len]
    }
}

impl<T, const N: usize> DerefMut for Fixed<T, N> {
    fn deref_mut(&mut self) -> &mut [T] {
        &mut self.items[..self.len]
    }
}

impl<T: PartialEq, const N: usize> PartialEq for Fixed<T, N> {
    fn eq(&self, other: &Fixed<T, N>) -> bool {
        **self == **other
    }
}

impl<T: Eq, const N: usize> Eq for Fixed<T, N> {}

impl<T: fmt::Debug, const N: usize> fmt::Debug for Fixed<T, N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<'a, T, const N: usize> IntoIterator for &'a Fixed<T, N> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// **A set of venues, by their places in the registry**: 256 of them, a
/// bit each. A build registers at most 256 modules, so every place is one
/// of these; a place past them is in no set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct VenueSet([u64; 4]);

impl VenueSet {
    pub const ALL: VenueSet = VenueSet([u64::MAX; 4]);
    pub const NONE: VenueSet = VenueSet([0; 4]);
    /// The places a set has.
    pub const PLACES: u16 = 256;

    /// The set and `venue`.
    #[must_use]
    pub const fn with(mut self, venue: VenueIx) -> VenueSet {
        if venue.0 < VenueSet::PLACES {
            self.0[(venue.0 / 64) as usize] |= 1 << (venue.0 % 64);
        }
        self
    }

    /// The set without `venue`.
    #[must_use]
    pub const fn without(mut self, venue: VenueIx) -> VenueSet {
        if venue.0 < VenueSet::PLACES {
            self.0[(venue.0 / 64) as usize] &= !(1 << (venue.0 % 64));
        }
        self
    }

    pub const fn has(&self, venue: VenueIx) -> bool {
        venue.0 < VenueSet::PLACES && self.0[(venue.0 / 64) as usize] & (1 << (venue.0 % 64)) != 0
    }

    pub const fn is_empty(&self) -> bool {
        self.0[0] | self.0[1] | self.0[2] | self.0[3] == 0
    }
}

/// **What a search is asked.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    /// The mint the trader gives.
    pub input: Address,
    /// The mint the trader receives: the input again for a cycle.
    pub output: Address,
    /// [`Mode::ExactIn`]: what the trader gives. [`Mode::ExactOut`]: what
    /// the trader receives.
    pub amount: u64,
    pub mode: Mode,
    pub slippage_bps: u32,
    /// The most steps a route may take.
    pub max_steps: u8,
    /// The venues a route may cross.
    pub venues: VenueSet,
    /// Whether the amount may be split over several routes, at most
    /// [`ROUTES_MOST`].
    pub split: bool,
    /// **The deposit, where the program takes a fee from it**: what the
    /// wallet gives, of which `amount` is what is left to swap. A split
    /// divides the deposit, and each route swaps its share less the fee
    /// the program takes of that share. `None` where no fee is taken from
    /// the input.
    pub deposit: Option<Deposit>,
    /// The keys of the transaction kept for the caller's own accounts.
    pub reserve_keys: u8,
    /// What a served trade is held to ([`guard::Limits::DEFAULT`] where the
    /// request says nothing).
    pub limits: guard::Limits,
    /// **The most pool quotes the ask may spend**, counted and not timed:
    /// at that many the search serves the best route that passed, and
    /// says it was cut ([`Spent::cut`]).
    pub work: u32,
    /// A deadline, as a safety net: an answer it cut says so.
    pub until: Option<Instant>,
    /// **Look at four steps after a route of fewer is served**, never to
    /// serve them, and say what they would have paid
    /// ([`Answer::deep_sample`]): what a caller sets on a sample of its
    /// asks, one in a hundred, to measure what the rule that four steps
    /// never displace fewer costs.
    pub sample_deep: bool,
}

/// **A deposit the program takes a fee from** ([`Ask::deposit`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deposit {
    /// What the wallet gives.
    pub amount: u64,
    /// The fee, in bps of what each route is given.
    pub fee_bps: u16,
}

/// **The most routes an answer serves**: one, or a split of up to this
/// many, each its own `swap` instruction in the transaction.
pub const ROUTES_MOST: usize = 4;

/// **The routes of an answer**: one, or those of a split, read as a slice
/// ([`Deref`]). Two are held in place, as an answer has always held them;
/// a split of three or four is held behind a box, so that an answer, which
/// a search moves from call to call, is no larger for the routes it rarely
/// has.
#[derive(Clone, PartialEq, Eq, Default)]
pub struct Routes(Held);

#[derive(Clone, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "two routes in place are the answer as it has always been; the box is for the rare split of more"
)]
enum Held {
    Inline(Fixed<Route, 2>),
    Boxed(Box<Fixed<Route, ROUTES_MOST>>),
}

impl Default for Held {
    fn default() -> Held {
        Held::Inline(Fixed::new())
    }
}

impl Routes {
    pub fn new() -> Routes {
        Routes::default()
    }

    /// Adds `route` at the end, or gives it back where [`ROUTES_MOST`]
    /// are held.
    #[expect(
        clippy::result_large_err,
        reason = "a route given back is one value, as Fixed::push gives it"
    )]
    pub fn push(&mut self, route: Route) -> Result<(), Route> {
        match &mut self.0 {
            Held::Inline(two) => match two.push(route) {
                Ok(()) => Ok(()),
                Err(route) => {
                    let mut more: Fixed<Route, ROUTES_MOST> = Fixed::new();
                    for held in two.iter() {
                        let _ = more.push(*held);
                    }
                    more.push(route)?;
                    self.0 = Held::Boxed(Box::new(more));
                    Ok(())
                }
            },
            Held::Boxed(more) => more.push(route),
        }
    }
}

impl<const N: usize> From<Fixed<Route, N>> for Routes {
    fn from(list: Fixed<Route, N>) -> Routes {
        let mut routes = Routes::new();
        for route in list.iter() {
            let _ = routes.push(*route);
        }
        routes
    }
}

impl Deref for Routes {
    type Target = [Route];

    fn deref(&self) -> &[Route] {
        match &self.0 {
            Held::Inline(two) => two,
            Held::Boxed(more) => more,
        }
    }
}

impl DerefMut for Routes {
    fn deref_mut(&mut self) -> &mut [Route] {
        match &mut self.0 {
            Held::Inline(two) => two,
            Held::Boxed(more) => more,
        }
    }
}

impl fmt::Debug for Routes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl<'a> IntoIterator for &'a Routes {
    type Item = &'a Route;
    type IntoIter = std::slice::Iter<'a, Route>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// **One step of a route**: a swap on one pool, at the amounts its module
/// priced on the state the market held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Step {
    pub pool: Address,
    pub pool_id: PoolId,
    pub venue: VenueIx,
    pub input: Address,
    pub output: Address,
    pub amount_in: u64,
    pub amount_out: u64,
    /// What the venue kept, in atoms of `fee_mint`
    /// ([`Quoted::fee_amount`](dad_venue::Quoted::fee_amount)).
    pub fee_amount: u64,
    pub fee_mint: Address,
    /// The arrays the step was priced with, which its leg names.
    pub walk: Walk,
    /// The turns of the swap loop on a pool that walks.
    pub walk_steps: Option<u16>,
    /// The slot of the state the step was priced on ([`Held::state_slot`](crate::market::Held::state_slot)).
    pub state_slot: u64,
    /// The pool's venue is one the build holds out of what it serves
    /// unless asked for. The search does not know which venues those are:
    /// it answers `false`, and the router sets it on the answer from the
    /// states of its venues.
    pub unverified: bool,
}

/// **A route**: its steps in order, and the share of the input it takes
/// in a split (10,000 alone).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Route {
    pub steps: Fixed<Step, 4>,
    pub share_bps: u16,
}

/// **The flags of a served route**, each a word a client must acknowledge
/// before it is built: a route served only because the request raised a
/// limit, or accepted an impact nothing measured, or whose pair migrates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Flags(u8);

impl Flags {
    pub const NONE: Flags = Flags(0);
    pub const FEE_OVER_LIMIT: Flags = Flags(1);
    pub const IMPACT_OVER_LIMIT: Flags = Flags(2);
    pub const IMPACT_UNKNOWN: Flags = Flags(4);
    pub const MIGRATING: Flags = Flags(8);

    /// Every flag, in the order of [`Flags::LABELS`].
    pub const ALL: [Flags; 4] = [
        Flags::FEE_OVER_LIMIT,
        Flags::IMPACT_OVER_LIMIT,
        Flags::IMPACT_UNKNOWN,
        Flags::MIGRATING,
    ];

    /// The words of the flags: the three a decline is labelled by, then
    /// `migrating`.
    pub const LABELS: [&'static str; 4] = [
        guard::Declined::LABELS[0],
        guard::Declined::LABELS[1],
        guard::Declined::LABELS[2],
        "migrating",
    ];

    /// The flag a route carries where the request let it past what
    /// `declined` says.
    pub const fn of(declined: &guard::Declined) -> Flags {
        match declined {
            guard::Declined::Fee { .. } => Flags::FEE_OVER_LIMIT,
            guard::Declined::Impact { .. } => Flags::IMPACT_OVER_LIMIT,
            guard::Declined::ImpactUnknown => Flags::IMPACT_UNKNOWN,
        }
    }

    /// These flags and `other`'s.
    #[must_use]
    pub const fn with(self, other: Flags) -> Flags {
        Flags(self.0 | other.0)
    }

    /// Whether every flag of `other` is set.
    pub const fn has(self, other: Flags) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The words of the flags set, in the order of [`Flags::LABELS`].
    pub fn labels(self) -> impl Iterator<Item = &'static str> {
        Flags::ALL
            .into_iter()
            .zip(Flags::LABELS)
            .filter(move |(flag, _)| self.has(*flag))
            .map(|(_, label)| label)
    }
}

/// Why a search stopped before it had looked at every candidate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    /// It spent [`Ask::work`].
    Work,
    /// It reached [`Ask::until`].
    Deadline,
}

/// **What an answer cost.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Spent {
    /// The pool quotes spent, as [`Ask::work`] counts them.
    pub quotes: u32,
    /// Where the search stopped short, why.
    pub cut: Option<Cut>,
    /// Whether a remembered route answered.
    pub memo: bool,
}

/// **Why a pool did not price.**
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Unpriced {
    /// Its module refused, with the account or the rule.
    Refused(Refusal),
    /// It is behind the gate ([`Status::Gated`](crate::market::Status::Gated)).
    #[default]
    Gated,
}

impl Unpriced {
    /// A fixed word, the refusal's own label or `reread_gate`.
    pub fn label(&self) -> &'static str {
        match self {
            Unpriced::Refused(refusal) => refusal.label(),
            Unpriced::Gated => "reread_gate",
        }
    }
}

/// **A pool of the pair that did not price**, and why: every pool that
/// carries both mints of the ask and did not price is one, in a served
/// answer as in a decline.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PoolRefusal {
    pub pool: Address,
    pub venue: VenueIx,
    pub why: Unpriced,
}

/// **A route the guard declined**, offered with its amounts, its fee and
/// why: a client that wants it raises the limit and asks again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeclinedRoute {
    /// The route as priced. A search offers no split it declined; a
    /// pinned split declined ([`super::judge`]) keeps its first two
    /// routes here, which nothing writes: its amounts are the whole
    /// trade's.
    pub routes: Fixed<Route, 2>,
    pub amount_in: u64,
    pub amount_out: u64,
    /// The fees of the whole trade ([`guard::trade_fee_bps`]).
    pub fee_bps: u16,
    pub why: guard::Declined,
}

impl Default for DeclinedRoute {
    fn default() -> DeclinedRoute {
        DeclinedRoute {
            routes: Fixed::new(),
            amount_in: 0,
            amount_out: 0,
            fee_bps: 0,
            why: guard::Declined::ImpactUnknown,
        }
    }
}

/// **A pair whose pools hold only dust**: the deepest, and what it holds
/// of the hub on its side, so a client can say how little it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dust {
    pub pool: Address,
    pub venue: VenueIx,
    pub hub_mint: Address,
    pub hub_amount: u64,
}

/// **What is being read for an ask**: the accounts a candidate needs and
/// the market does not hold, and whether a mint's pools are still being
/// looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Fetching {
    /// The first accounts asked for.
    pub accounts: Fixed<Address, 8>,
    /// A mint's pools are being looked for, not only accounts read.
    pub discovering: bool,
}

/// **A served answer.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    /// The route, or the routes of a split.
    pub routes: Routes,
    pub amount_in: u64,
    pub amount_out: u64,
    /// The least output (exact-in) or the most input (exact-out) the
    /// slippage accepts.
    pub threshold: u64,
    /// The guard's measures of the trade.
    pub measured: guard::Measured,
    pub flags: Flags,
    /// The route spends its threshold, whatever its quoted input:
    /// exact-out, built fed with the most the wallet accepts.
    pub spends_threshold: bool,
    /// The amount asked, where the route fills only part of it: a buy past
    /// what a curve still sells.
    pub partial: Option<u64>,
    /// The pools of the pair that did not price, in the pair's fixed order.
    pub refusals: Fixed<PoolRefusal, 16>,
    /// The routes the guard declined, offered after the one served.
    pub declined: Fixed<DeclinedRoute, 4>,
    /// Whether every pool the two mints can have was looked for.
    pub looked: Looked,
    /// The pair is moving from a pool that stopped to its successor.
    pub migrating: bool,
    /// The newest slot the market held ([`Market::head`](crate::market::Market::head)).
    pub context_slot: u64,
    pub spent: Spent,
    /// Where the ask sampled four steps ([`Ask::sample_deep`]): what the
    /// best route of four steps that passes the guard and builds would
    /// have paid (exact in), or what the wallet would have spent on it
    /// (exact out). `None` where none does, or the ask did not sample.
    pub deep_sample: Option<u64>,
}

/// **Why there is no answer.** A closed list, each with its label
/// ([`NoAnswer::label`]). Where several hold, the search says which, and
/// says "no route" last, after every other; the order of the variants is
/// not that order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "an answer is one value, with no allocation: a declined route is carried in place"
)]
pub enum NoAnswer {
    /// The amount is zero.
    ZeroAmount,
    /// The amount buys no atom: `pools_of_pair` where the pair has a pool.
    NothingToSell { pools_of_pair: bool },
    /// Every pool was looked for and the chain has none for the pair
    /// within the steps asked.
    NoRoute,
    /// A cycle was asked and none pays.
    NoCycle,
    /// Pools of the pair exist and none fills the amount.
    NoDepth,
    /// The pair's pools hold only dust.
    LowLiquidity(Dust),
    /// A candidate is not held and was not read in time.
    Fetching(Fetching),
    /// A pool of the pair is behind the gate.
    Gated,
    /// The venues asked for removed every pool.
    FilteredOut,
    /// The transfers of this mint are stopped.
    TransferGuard(Address),
    /// The pool of the pair refused.
    Refused(PoolRefusal),
    /// Routes priced and the guard declined each: the best decline and its
    /// route.
    Declined(guard::Declined, DeclinedRoute),
    /// The best route does not build, with the build's word.
    Unbuildable(&'static str),
    /// The work was spent before a route passed.
    WorkSpent,
    /// More pools of the pair are behind the gate than one request
    /// reads: `behind` were still behind after the `read` it read. What
    /// it read is held, so the next request reads the next ones. Said by
    /// who reads for a request, never by a search.
    GatedPast { behind: u32, read: u32 },
    /// The route moves a token of this token program, which runs a build
    /// the caller does not accept. Said by who holds the programs a route
    /// runs, never by a search.
    TokenProgramUnverified(Address),
    /// A pool of the pair is behind the gate, and the read of it was not
    /// sent: the calls the node is asked a second are spent. Said by who
    /// reads for a request, never by a search.
    RereadBusy,
    /// A pool of the pair is behind the gate, and the node did not answer
    /// the read of it in time. Said by who reads for a request, never by a
    /// search.
    RereadUnanswered,
}

impl NoAnswer {
    /// **Every label there is**, in the order of the variants: one word a
    /// variant, the guard's own for a decline. Made from the enum: the
    /// three of a decline are [`guard::Declined::LABELS`].
    ///
    /// These are the search's own words, for its tests and its counts.
    /// They are not what a client reads: the wire's `reason` (the words
    /// clients already match) and its `code` are the API crate's, mapped
    /// from the answer ([`NoAnswer`]) and its fields there.
    pub const LABELS: [&'static str; 20] = [
        "zero_amount",
        "nothing_to_sell",
        "no_pool",
        "no_cycle",
        "no_depth",
        "low_liquidity",
        "fetching",
        "reread_gate",
        "filtered_out",
        "transfer_guard",
        "refused",
        guard::Declined::LABELS[0],
        guard::Declined::LABELS[1],
        guard::Declined::LABELS[2],
        "unbuildable",
        "work_spent",
        "reread_limit",
        "token_program_unverified",
        "reread_busy",
        "reread_unanswered",
    ];

    /// A fixed string, so that answers can be counted ([`NoAnswer::LABELS`]).
    /// The match has no wildcard: a variant without its label does not
    /// compile.
    pub const fn label(&self) -> &'static str {
        match self {
            NoAnswer::ZeroAmount => NoAnswer::LABELS[0],
            NoAnswer::NothingToSell { .. } => NoAnswer::LABELS[1],
            NoAnswer::NoRoute => NoAnswer::LABELS[2],
            NoAnswer::NoCycle => NoAnswer::LABELS[3],
            NoAnswer::NoDepth => NoAnswer::LABELS[4],
            NoAnswer::LowLiquidity(_) => NoAnswer::LABELS[5],
            NoAnswer::Fetching(_) => NoAnswer::LABELS[6],
            NoAnswer::Gated => NoAnswer::LABELS[7],
            NoAnswer::FilteredOut => NoAnswer::LABELS[8],
            NoAnswer::TransferGuard(_) => NoAnswer::LABELS[9],
            NoAnswer::Refused(_) => NoAnswer::LABELS[10],
            NoAnswer::Declined(declined, _) => declined.label(),
            NoAnswer::Unbuildable(_) => NoAnswer::LABELS[14],
            NoAnswer::WorkSpent => NoAnswer::LABELS[15],
            NoAnswer::GatedPast { .. } => NoAnswer::LABELS[16],
            NoAnswer::TokenProgramUnverified(_) => NoAnswer::LABELS[17],
            NoAnswer::RereadBusy => NoAnswer::LABELS[18],
            NoAnswer::RereadUnanswered => NoAnswer::LABELS[19],
        }
    }
}

impl fmt::Display for NoAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

impl std::error::Error for NoAnswer {}

/// **What a route costs as a transaction**, as the build would write it,
/// with no instruction written: what a search asks before it serves a
/// route ([`Buildable::shape`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    /// The accounts the transaction names.
    pub keys: u8,
    pub compute_units: u32,
    /// The bytes of the accounts it loads.
    pub loaded_bytes: u32,
    /// Its bytes on the wire.
    pub wire_bytes: u16,
    /// Exact-out: the route as the build reads it. With whether a mint of
    /// the route may withhold a transfer fee, it says what the wallet
    /// spends on it and whether that is its threshold
    /// ([`ExactOutRoute::spend`], [`ExactOutRoute::spends_cap`]). `None`
    /// exact-in, where the wallet spends what it asked. A search does not
    /// read it: it ranks exact-out routes by the same rule itself.
    pub spend: Option<ExactOutRoute>,
}

/// **Whether a route builds**, and what it costs: the assembler's answer,
/// asked by a search before it serves a route. A route that does not
/// build is not served, with the build's word.
pub trait Buildable {
    fn shape(&self, routes: &[Route], ask: &Ask) -> Result<Shape, &'static str>;

    /// **Whether a route over `pools` may be one of several in a
    /// transaction**: through the `swap` program, every venue with a live
    /// row in its config. A route of one step on a venue with none builds
    /// alone, as the venue's own instruction, and in no split. Every route
    /// may, unless the build says otherwise.
    fn joins(&self, pools: &[PoolId]) -> bool {
        let _ = pools;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use guard::{Against, Declined};

    /// Where an answer's label sits in [`NoAnswer::LABELS`]. Neither match
    /// has a wildcard: a variant added to either enum without a place here
    /// does not compile.
    fn place(answer: &NoAnswer) -> usize {
        match answer {
            NoAnswer::ZeroAmount => 0,
            NoAnswer::NothingToSell { .. } => 1,
            NoAnswer::NoRoute => 2,
            NoAnswer::NoCycle => 3,
            NoAnswer::NoDepth => 4,
            NoAnswer::LowLiquidity(_) => 5,
            NoAnswer::Fetching(_) => 6,
            NoAnswer::Gated => 7,
            NoAnswer::FilteredOut => 8,
            NoAnswer::TransferGuard(_) => 9,
            NoAnswer::Refused(_) => 10,
            NoAnswer::Declined(declined, _) => match declined {
                Declined::Fee { .. } => 11,
                Declined::Impact { .. } => 12,
                Declined::ImpactUnknown => 13,
            },
            NoAnswer::Unbuildable(_) => 14,
            NoAnswer::WorkSpent => 15,
            NoAnswer::GatedPast { .. } => 16,
            NoAnswer::TokenProgramUnverified(_) => 17,
            NoAnswer::RereadBusy => 18,
            NoAnswer::RereadUnanswered => 19,
        }
    }

    fn every_answer() -> Vec<NoAnswer> {
        let key = Address::new_from_array([7; 32]);
        let dust = Dust {
            pool: key,
            venue: VenueIx(3),
            hub_mint: key,
            hub_amount: 5_000_000,
        };
        let fee = Declined::Fee {
            bps: 1_200,
            limit: 1_000,
            route: 0,
            step: 1,
            step_bps: 1_100,
        };
        let impact = Declined::Impact {
            bps: 6_000,
            limit: 5_000,
            against: Against::Own,
        };
        vec![
            NoAnswer::ZeroAmount,
            NoAnswer::NothingToSell {
                pools_of_pair: true,
            },
            NoAnswer::NothingToSell {
                pools_of_pair: false,
            },
            NoAnswer::NoRoute,
            NoAnswer::NoCycle,
            NoAnswer::NoDepth,
            NoAnswer::LowLiquidity(dust),
            NoAnswer::Fetching(Fetching::default()),
            NoAnswer::Gated,
            NoAnswer::FilteredOut,
            NoAnswer::TransferGuard(key),
            NoAnswer::Refused(PoolRefusal {
                pool: key,
                venue: VenueIx(1),
                why: Unpriced::Refused(Refusal::Inactive("the curve is complete")),
            }),
            NoAnswer::Declined(fee, DeclinedRoute::default()),
            NoAnswer::Declined(impact, DeclinedRoute::default()),
            NoAnswer::Declined(Declined::ImpactUnknown, DeclinedRoute::default()),
            NoAnswer::Unbuildable("wire_limit"),
            NoAnswer::WorkSpent,
            NoAnswer::GatedPast {
                behind: 6,
                read: 64,
            },
            NoAnswer::TokenProgramUnverified(key),
            NoAnswer::RereadBusy,
            NoAnswer::RereadUnanswered,
        ]
    }

    /// The labels and the answers are one list: each answer reads the
    /// label at its place, every label is some answer's, and no label is
    /// there twice.
    #[test]
    fn every_answer_is_labelled_from_the_enum() {
        // The words, pinned: a word changed is a change to every count
        // read by it.
        assert_eq!(
            NoAnswer::LABELS,
            [
                "zero_amount",
                "nothing_to_sell",
                "no_pool",
                "no_cycle",
                "no_depth",
                "low_liquidity",
                "fetching",
                "reread_gate",
                "filtered_out",
                "transfer_guard",
                "refused",
                "fee_over_limit",
                "impact_over_limit",
                "impact_unknown",
                "unbuildable",
                "work_spent",
                "reread_limit",
                "token_program_unverified",
                "reread_busy",
                "reread_unanswered",
            ]
        );
        let mut seen = [false; NoAnswer::LABELS.len()];
        for answer in every_answer() {
            assert_eq!(
                answer.label(),
                NoAnswer::LABELS[place(&answer)],
                "{answer:?}"
            );
            assert_eq!(answer.to_string(), answer.label());
            seen[place(&answer)] = true;
        }
        assert!(seen.iter().all(|&s| s), "a label no answer reads: {seen:?}");
        let mut unique = NoAnswer::LABELS.to_vec();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), NoAnswer::LABELS.len());
        // A decline is counted by the guard's word.
        for answer in every_answer() {
            if let NoAnswer::Declined(declined, _) = answer {
                assert_eq!(answer.label(), declined.label());
            }
        }
    }

    #[test]
    fn a_fixed_list_holds_its_capacity_and_reads_as_its_values() {
        let mut list: Fixed<u64, 3> = Fixed::new();
        assert!(list.is_empty());
        assert_eq!(Fixed::<u64, 3>::CAPACITY, 3);
        assert_eq!(list.push(1), Ok(()));
        assert_eq!(list.push(2), Ok(()));
        assert_eq!(list.push(3), Ok(()));
        assert!(list.is_full());
        // Full: the value comes back, and nothing moved.
        assert_eq!(list.push(4), Err(4));
        assert_eq!(&list[..], &[1, 2, 3]);
        list.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(&list[..], &[3, 2, 1]);
        assert_eq!(list.pop(), Some(1));
        assert_eq!(list.len(), 2);
        // What was taken out is not read again, and lists with the same
        // values are equal whatever their spare places held.
        let mut other: Fixed<u64, 3> = Fixed::new();
        other.push(3).unwrap();
        other.push(2).unwrap();
        assert_eq!(list, other);
        assert_eq!(format!("{list:?}"), "[3, 2]");
        list.truncate(1);
        assert_eq!(&list[..], &[3]);
        list.clear();
        assert_eq!(list.pop(), None);
        assert_eq!(list, Fixed::new());
        assert_eq!((&other).into_iter().sum::<u64>(), 5);
    }

    #[test]
    fn a_venue_set_holds_its_places_and_no_other() {
        let set = VenueSet::NONE
            .with(VenueIx(0))
            .with(VenueIx(63))
            .with(VenueIx(64))
            .with(VenueIx(255));
        for place in 0..VenueSet::PLACES {
            assert_eq!(
                set.has(VenueIx(place)),
                [0, 63, 64, 255].contains(&place),
                "{place}"
            );
            assert!(VenueSet::ALL.has(VenueIx(place)));
            assert!(!VenueSet::NONE.has(VenueIx(place)));
        }
        // No place past the registry's.
        assert!(!VenueSet::ALL.has(VenueIx(256)));
        assert_eq!(VenueSet::NONE.with(VenueIx(256)), VenueSet::NONE);
        assert!(VenueSet::NONE.is_empty() && !set.is_empty());
        let less = set.without(VenueIx(63));
        assert!(!less.has(VenueIx(63)) && less.has(VenueIx(64)));
        assert_eq!(VenueSet::ALL.without(VenueIx(256)), VenueSet::ALL);
    }

    #[test]
    fn a_flag_is_set_by_what_was_let_past_and_read_as_its_word() {
        let impact = Declined::Impact {
            bps: 6_000,
            limit: 5_000,
            against: Against::Own,
        };
        let flags = Flags::of(&impact).with(Flags::MIGRATING);
        assert!(flags.has(Flags::IMPACT_OVER_LIMIT) && flags.has(Flags::MIGRATING));
        assert!(!flags.has(Flags::FEE_OVER_LIMIT));
        assert_eq!(
            flags.labels().collect::<Vec<_>>(),
            ["impact_over_limit", "migrating"]
        );
        assert!(Flags::NONE.is_empty() && Flags::NONE.labels().next().is_none());
        // Each flag a bit of its own, and each decline's flag its word.
        let all = Flags::ALL.iter().fold(Flags::NONE, |all, f| all.with(*f));
        assert_eq!(all.labels().collect::<Vec<_>>(), Flags::LABELS);
        assert_eq!(
            Flags::of(&Declined::ImpactUnknown).labels().next(),
            Some(Declined::ImpactUnknown.label())
        );
        assert_eq!(Flags::of(&impact).labels().next(), Some(impact.label()));
    }
}
