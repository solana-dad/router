//! **The market a search reads**: the pools a caller holds, each of one
//! moment, and the mints they join.
//!
//! A search reads nothing else. The router's index is one market, kept by
//! the writer that follows the chain; a server that answers quotes from
//! what it holds can be another; [`memory::MemoryMarket`] is one held in
//! memory, which the search's tests read in place of the index. Whatever
//! the market, the search is one function, and it answers the same on the
//! same pools, and the same states of them.
//!
//! What a market answers:
//!
//! - **numbers for what it holds**: a mint is a [`MintId`] and a pool a
//!   [`PoolId`], which the market gives and keeps while it holds them; a
//!   venue is its place in the registry, a [`VenueIx`];
//! - **a pool's state** ([`Market::pool`]): the pool as its module opened
//!   it, the accounts its quotes read, all of one moment, its venue's
//!   place, its address and its text, the slot of that moment and what the
//!   market says of the pool ([`Held`], [`Status`]). A reader's hold on it ([`Pinned`]) keeps
//!   the state whole while it lasts, whatever the market publishes
//!   meanwhile. A few about to be priced are held at once ([`Market::hold`]),
//!   so that a market in memory fetches what their quotes read together;
//! - **the pools of a mint** ([`Market::edges`]) **and of a pair**
//!   ([`Market::pair`]), in one fixed order: by the base58 text of each
//!   pool's address ([`order`]), never by arrival, a hash or a pointer. A
//!   busy mint ([`BUSY`]) answers none of its own: its pools are read from
//!   the other mint of each, or by the pair. A list holds every pool the
//!   market holds whose module opened it, whether it trades, stopped or
//!   misses an account; and a market may list a pool whose account names
//!   its two mints though its module could not open it yet, for an account
//!   it does not hold or that is not on chain: a **stand-in**,
//!   [`Status::Missing`] (or [`Status::Absent`], refused so) with that
//!   account, its pair as its account names it, its sides' token programs
//!   not known, every quote, spot answer and leg refused with that
//!   account. No other pool is listed: a pool whose module refuses its
//!   bytes is in no list, and a pool whose own account is not on chain is
//!   not held at all;
//! - **the ranks of a pair of many pools** ([`Market::top`]): for each way
//!   and each amount of a ladder ([`RANK_AMOUNTS`]), the pools that pay
//!   most;
//! - **the neighbours of a mint, deepest first** ([`Market::near`]);
//! - **how many pools a mint has**, busy or not ([`Market::degree`]);
//! - **what is known of a mint**: its token program, decimals, transfer
//!   fee and guards ([`MintInfo`]); whether every pool it can have was
//!   looked for ([`Looked`]); the last state of a pool of its pair that
//!   stopped trading ([`Market::stopped`]) and whether the pair is moving
//!   to another pool ([`Market::migrating`]); a number that moves whenever
//!   one of its pools comes, goes or changes status ([`Market::epoch`]);
//! - **the chain's clock and the newest slot held**.
//!
//! A market is read and never waited on: no method waits for the writer,
//! and none runs the caller's code under a lock. An ask says when it
//! begins and ends ([`Reading`]), so that a market that numbers a pool
//! with a number it gave before does so only once no ask that could hold
//! that number runs.

pub mod memory;

use std::cmp::Ordering;
use std::fmt;
use std::ops::Deref;

use dad_token::fee::TransferFeeConfig;
use dad_token::mint::{self as token_mint, TransferGuards};
use dad_venue::{Accounts, Address, Clock, Pool, Refusal};

use crate::route::Ahead;

/// **A mint with more pools than this is busy**: it keeps no list of its
/// pools a reader sees, as one list would be read whole by every search
/// that crosses it. Its pools are read from the other mint of each
/// ([`Market::edges`]), or by the pair ([`Market::pair`]). A hub is busy
/// whatever its count.
pub const BUSY: usize = 256;

/// **A pair with at least this many pools has ranks** ([`Market::top`]):
/// a search prices the pools that rank around its amount, and not every
/// pool of the pair.
pub const RANKED: usize = 24;

/// The most pools a rank holds: those that pay most at one amount.
pub const TOP: usize = 8;

/// **The ladder of amounts a pair is ranked at**, in atoms of the mint
/// that goes in: 16³ to 16¹³, a band each ([`Market::top`]).
pub const RANK_AMOUNTS: [u64; 11] = {
    let mut amounts = [0u64; 11];
    let mut band = 0;
    while band < amounts.len() {
        amounts[band] = 1 << (4 * (band + 3));
        band += 1;
    }
    amounts
};

/// A mint, as a market numbers it while it holds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct MintId(pub u32);

/// **A pool, as a market numbers it while it holds it.** Once the pool is
/// let go its number may be given to another, but never while an ask that
/// began before holds it ([`Reading`]): a holder that keeps a number past
/// one ask (a memo, a route answered and built later) checks that the
/// state it pins is still the pool it kept, its [`Held::key`] against the
/// address it holds ([`Step::pool`](crate::route::Step::pool)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct PoolId(pub u32);

/// **A venue, by its place in the registry**: the order its module was
/// registered in, from 0. A build registers at most 256.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct VenueIx(pub u16);

/// **One pool of a mint**: the mint on its other side, the pool, its
/// venue, and the pool's place in the fixed order ([`order`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Edge {
    pub other: MintId,
    pub pool: PoolId,
    pub venue: VenueIx,
    /// [`order`] of the pool's text: two edges whose `order` differs are in
    /// that order, and two whose `order` ties are in the order of their
    /// texts.
    pub order: u32,
}

// A mint's edges are read whole, a cache line holding four.
const _: () = assert!(size_of::<Edge>() == 16);

/// The most pools held at once ([`Market::hold`]): few enough that a market
/// that lends its states from a few places of each thread's own has one
/// left for what a quote reads besides.
pub const HELD: usize = 7;

/// The states of a few pools, held at once ([`Market::hold`]).
pub type Pins<P> = [Option<P>; HELD];

/// The base58 alphabet, in the order of its characters' bytes: the order
/// of two texts is the order of their digits.
const ALPHABET: &[u8; 58] = b"123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz";

/// **The digit of each byte in base 58**: its place in [`ALPHABET`], and
/// the least digit for a byte outside it. Worked out once, when the crate
/// is compiled: [`order`] reads a place of it for each character.
const DIGITS: [u8; 256] = {
    let mut digits = [0u8; 256];
    let mut d = 0;
    while d < ALPHABET.len() {
        digits[ALPHABET[d] as usize] = d as u8;
        d += 1;
    }
    digits
};

/// The characters of a text [`order`] packs.
pub const ORDER_CHARS: usize = 5;

/// **A pool's place in the fixed order, from its address's base58
/// text**: its first [`ORDER_CHARS`] characters as the digits of a number
/// in base 58, the first the most significant; a text shorter than that
/// counts its missing characters as the least digit. Two texts whose
/// numbers differ are in the order of their numbers, which is the order
/// of their bytes; two whose numbers tie are compared as text
/// ([`text_order`]). A character outside the alphabet, which no address's
/// text has, counts as the least digit too.
pub const fn order(text: &str) -> u32 {
    let bytes = text.as_bytes();
    let mut packed = 0u32;
    let mut at = 0;
    while at < ORDER_CHARS {
        let digit = if at < bytes.len() {
            DIGITS[bytes[at] as usize] as u32
        } else {
            0
        };
        // 58⁵ fits a u32.
        packed = packed * 58 + digit;
        at += 1;
    }
    packed
}

/// **The fixed order of two pools**, each given as its [`order`] and its
/// text: by `order`, and where it ties by the text.
pub fn text_order(a: (u32, &str), b: (u32, &str)) -> Ordering {
    a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1))
}

/// **A list of edges a market writes into** ([`Market::edges`],
/// [`Market::pair`]). A reader keeps one and hands it to every call: it
/// is cleared, not freed, and once it has grown to a mint's pools no call
/// allocates.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Edges(Vec<Edge>);

impl Edges {
    pub const fn new() -> Edges {
        Edges(Vec::new())
    }

    pub fn with_capacity(edges: usize) -> Edges {
        Edges(Vec::with_capacity(edges))
    }

    /// The bytes the list holds, at its capacity.
    pub(crate) fn held(&self) -> usize {
        self.0.capacity() * size_of::<Edge>()
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn push(&mut self, edge: Edge) {
        self.0.push(edge);
    }
}

impl Deref for Edges {
    type Target = [Edge];

    fn deref(&self) -> &[Edge] {
        &self.0
    }
}

/// **What a market says of a pool**, beside its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Priced on what is held.
    Trades,
    /// Priced up to what is held: a quote that walks past it reads an
    /// account the market let go, and is refused with its address.
    Narrowed,
    /// Its account says it does not trade, with the module's reason.
    Stopped(&'static str),
    /// An account its quotes read is not held: asked for, with its
    /// address.
    Missing(Address),
    /// Its module refused it for an account not on chain
    /// ([`Refusal::Absent`]): no read prices it, and it is asked for by no
    /// one. Refused `absent` with its address, a refusal of the pool and
    /// no account to read; the write that brings the account opens it
    /// again. An account held not on chain is no lack of itself: a module
    /// reads it as a state (a pair's bitmap extension or a pool's oracle
    /// never made, read as none) or refuses the pool so.
    Absent(Address),
    /// Written before the last gap in what the market follows, and not
    /// read again since: no quote is served from it until it is.
    Gated,
    /// Its module refuses its bytes, with the refusal: the pool is in no
    /// list ([`Market::edges`]) and in no route, and its last state is
    /// what [`Market::pool`] still holds of it.
    Refused(Refusal),
}

/// **Whether every pool a mint can have was looked for**: the pools its
/// venues derive from it and those a directory of pools lists for it. A
/// search says there is no route for a pair only where both mints answer
/// [`Looked::Complete`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Looked {
    /// Every one was looked for: what the market holds is all there is.
    Complete,
    /// Some are being read.
    Fetching,
    /// Not looked for yet.
    Unknown,
}

/// **One pool at one moment**, as a reader holds it ([`Pinned::held`]).
#[derive(Clone)]
pub struct Held<'m> {
    pub pool: &'m dyn Pool,
    /// The pool's venue, by its place in the registry: what a step names
    /// and an ask's venues filter, for a pool reached by its number alone
    /// ([`Market::top`]) as for one reached by an edge.
    pub venue: VenueIx,
    /// What the pool's quotes and legs read besides the pool, of the same
    /// moment as the pool.
    pub accounts: &'m dyn Accounts,
    pub key: Address,
    /// The base58 text of `key`, written once.
    pub text: &'m str,
    /// [`order`] of `text`, worked out once with it: the pool's place in
    /// the fixed order, which a price carries, read without the text.
    pub order: u32,
    /// The oldest slot among the accounts of the pool that move: the slot
    /// the state is of.
    pub state_slot: u64,
    pub status: &'m Status,
}

impl fmt::Debug for Held<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Held")
            .field("venue", &self.venue)
            .field("text", &self.text)
            .field("order", &self.order)
            .field("state_slot", &self.state_slot)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

/// **A reader's hold on one pool state** ([`Market::pool`],
/// [`Market::stopped`]): the state stays whole while the hold lasts,
/// whatever the market publishes meanwhile, and is read through
/// [`Pinned::held`].
///
/// A hold is a trait and not a reference: the state a market publishes can
/// be one a writer replaces while a reader holds it, which the hold keeps
/// alive, and what the reader reads borrows from the hold.
pub trait Pinned {
    fn held(&self) -> Held<'_>;
}

impl<P: Pinned + ?Sized> Pinned for &P {
    fn held(&self) -> Held<'_> {
        (**self).held()
    }
}

/// **A mint as its account says**: what a route that moves it is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mint {
    /// The token program it lives under: the owner of its account.
    pub program: Address,
    pub decimals: u8,
    /// What its transfers withhold, both schedules; `None` where they
    /// withhold nothing.
    pub transfer_fee: Option<TransferFeeConfig>,
    /// What can stop its transfers.
    pub guards: TransferGuards,
}

impl Mint {
    /// The mint at `key`, from what `accounts` hold of it: refused where
    /// it is not held or not on chain, with its address, and where its
    /// account is no token program's mint.
    pub fn read(accounts: &dyn Accounts, key: &Address) -> Result<Mint, Refusal> {
        let program = token_mint::token_program_of(accounts, key)?;
        let decimals = token_mint::decimals(&accounts.data(key)?)?;
        Ok(Mint {
            program,
            decimals,
            transfer_fee: token_mint::transfer_fee(accounts, key, &program)?,
            guards: token_mint::guards(accounts, key, &program)?,
        })
    }
}

/// **What a market knows of a mint** ([`Market::mint_info`]): its address,
/// and the mint its account is or why there is none. A mint that is not
/// held, or does not read, fails closed: no route moves it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MintInfo {
    pub key: Address,
    pub mint: Result<Mint, Refusal>,
}

impl MintInfo {
    /// The mint at `key`, from what `accounts` hold ([`Mint::read`]).
    pub fn read(accounts: &dyn Accounts, key: Address) -> MintInfo {
        MintInfo {
            key,
            mint: Mint::read(accounts, &key),
        }
    }
}

/// The later clocks a spot is read at, the latest first: slots, seconds and
/// epochs on ([`Spot::of`]).
const LATER: [(u64, i64, u64); 4] = [
    (1 << 32, 10 * 365 * 86_400, 1),
    (216_000, 86_400, 0),
    (9_000, 3_600, 0),
    (150, 60, 0),
];

/// The slot after a state's own, slots and seconds on: a pool whose price
/// steps with the slot can pay more there than at its state's clock and at
/// every clock of [`LATER`].
const NEXT: (u64, i64) = (1, 1);

/// The amounts a pool's small-trade bound is read at ([`Spot::of`]): one
/// under each power of two to this one, where a fraction's floor leaves
/// about the most.
const SMALL_BITS: u32 = 23;

/// **What a pool can pay, worked out once a state**: its spot answer for
/// `2^shift` atoms of one of its mints in, exact in
/// ([`Pool::at_spot`]), the most of it at the
/// clock of its moment, a slot on, and at the latest later clock it answers
/// at, of ten years and an epoch on, a day, an hour or a minute. A market
/// keeps one each side with the state ([`Market::spot`]), so that a search
/// bounds what the pool pays at any amount up to `2^shift` with one
/// multiplication ([`Spot::ceiling`]) and reads no account.
///
/// It bounds every quote of the state: the spot rate of an amount only
/// grows with it (a fee that falls with the size of a swap is taken at the
/// amount, one that grows at no size), and a fee that falls with time is
/// taken at the later clock. What a swap is paid over its spot answer, the
/// rounding of a fee ([`Pool::small_trade_bound`]),
/// is less than an atom in of the fee: the ceiling adds two atoms in's
/// worth and three atoms, the rounding of the answer kept included. An
/// atom of a fee that takes most of a swap is worth many of those: such a
/// pool has no bound, and a search reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Spot(u64);

impl Spot {
    /// No bound known: a search reads the pool.
    pub const NONE: Spot = Spot(0);

    /// The state has no spot answer that way: it pays nothing.
    pub const NOTHING: Spot = Spot(u64::MAX);

    /// Known, the top bit; the shift, the next six; whether the answer
    /// moves with time, the next; the answer over 128, rounded up, the rest.
    const KNOWN: u64 = 1 << 63;
    const MOVES: u64 = 1 << 56;
    const WORTH: u64 = (1 << 56) - 1;
    /// The most an answer read may be: past it, a smaller amount is read.
    const MOST: u64 = 1 << 63;
    /// The amount first read, whose answer says the largest to read.
    pub(crate) const PROBE: u8 = 32;

    const fn new(worth: u64, shift: u8, moves: bool) -> Spot {
        let moves = if moves { Spot::MOVES } else { 0 };
        Spot(Spot::KNOWN | ((shift as u64) << 57) | moves | worth.div_ceil(128))
    }

    /// The spot answer for `2^shift` atoms in, rounded up to 128 atoms.
    pub const fn worth(self) -> u64 {
        (self.0 & Spot::WORTH) * 128
    }

    /// **Whether the answer moves with time**: read a slot on or at a later
    /// clock it was a basis point or more over the state's (a price that
    /// steps with the slot, a fee that falls with time). The bound is the later clock's, and a pool read now pays less.
    pub const fn moves(self) -> bool {
        self.known() && self.0 != Spot::NOTHING.0 && self.0 & Spot::MOVES != 0
    }

    /// The amount in it was read at: `2^shift` atoms.
    pub const fn shift(self) -> u8 {
        ((self.0 >> 57) & 63) as u8
    }

    /// **The spot of `pool` for `input` in**, on `accounts` at `clock`
    /// a slot on, and at the latest later clock it answers at (ten years
    /// on, a day, an hour or a minute);
    /// [`Spot::NONE`] where it refuses at `clock`: a pool reads some
    /// accounts live, and the refusal may be lifted while the state stands. Read at the largest
    /// amount, a power of two, whose answer is under `2^63`: an amount past
    /// it would pay more than any vault holds.
    pub fn of(pool: &dyn Pool, accounts: &dyn Accounts, clock: &Clock, input: Address) -> Spot {
        let read = |clock: &Clock, shift: u8| {
            pool.at_spot(&dad_venue::Query {
                accounts,
                clock,
                input,
                amount: 1 << shift,
                mode: dad_venue::Mode::ExactIn,
                walk: dad_venue::Walk::WIDEST,
            })
        };
        // Refused at the state's own clock: not known, and no later clock is
        // read, as nothing it says would be kept (a pool of a venue that
        // refuses an old price is asked so at every slot). A pool reads its
        // mints, its venue's config and the sysvars live, with no new
        // state, and a refusal for one of them (a mint not held yet) may
        // be lifted while this state stands.
        let Ok(now) = read(clock, Spot::PROBE) else {
            return Spot::NONE;
        };
        // The latest clock the pool answers at, of ten years on, a day, an
        // hour and a minute (a curve past its end answers no later): a fee
        // that falls with time is taken there.
        let later = LATER
            .iter()
            .map(|&(slots, seconds, epochs)| Clock {
                slot: clock.slot.saturating_add(slots),
                unix_timestamp: clock.unix_timestamp.saturating_add(seconds),
                epoch: clock.epoch.saturating_add(epochs),
            })
            .find(|later| read(later, Spot::PROBE).is_ok());
        let next = Clock {
            slot: clock.slot.saturating_add(NEXT.0),
            unix_timestamp: clock.unix_timestamp.saturating_add(NEXT.1),
            epoch: clock.epoch,
        };
        // With what it answers now, the most of it then.
        let at = |now: u64, shift: u8| -> Option<(u64, bool)> {
            let mut then = read(&next, shift).unwrap_or(0);
            if let Some(later) = &later {
                then = then.max(read(later, shift).ok()?);
            }
            // Moving, where a later answer is a basis point or more over
            // now's: under that, the bound is as tight.
            let moves = u128::from(then) * 10_000 > u128::from(now) * 10_001;
            Some((now.max(then), moves))
        };
        let Some((probe, _)) = at(now, Spot::PROBE) else {
            return Spot::NONE;
        };
        // The largest shift whose answer the probe says is under 2^63: a
        // rate of `probe / 2^32` an atom.
        let bits = 64 - probe.leading_zeros() as u8;
        let mut shift = (62 + Spot::PROBE).saturating_sub(bits).min(62);
        loop {
            let now = read(clock, shift).ok();
            let Some((worth, moves)) = now.and_then(|now| at(now, shift)) else {
                return Spot::NONE;
            };
            if worth < Spot::MOST {
                let spot = Spot::new(worth, shift, moves);
                // What the rounding of a fee leaves a small swap, over the
                // atoms the ceiling adds for it: no bound holds it.
                let beaten = (1..=SMALL_BITS).any(|bits| {
                    pool.small_trade_bound(&dad_venue::Query {
                        accounts,
                        clock,
                        input,
                        amount: (1 << bits) - 1,
                        mode: dad_venue::Mode::ExactIn,
                        walk: dad_venue::Walk::WIDEST,
                    }) > spot.slack()
                });
                return if beaten { Spot::NONE } else { spot };
            }
            if shift == 0 {
                return Spot::NONE;
            }
            shift = shift.saturating_sub(2);
        }
    }

    /// A spot answering `worth` for `2^shift` atoms in: a test's own.
    #[cfg(test)]
    pub(crate) const fn drawn(worth: u64, shift: u8) -> Spot {
        Spot::new(worth, shift, false)
    }

    /// Whether a bound is known.
    pub const fn known(self) -> bool {
        self.0 & Spot::KNOWN != 0
    }

    /// **The most a quote of `amount` in pays**: `None` where no bound is
    /// known or `amount` is past `2^shift`, and the pool is read instead.
    pub fn ceiling(self, amount: u64) -> Option<u64> {
        if self == Spot::NOTHING {
            return Some(0);
        }
        let shift = self.shift();
        if !self.known() || u128::from(amount) > 1u128 << shift {
            return None;
        }
        let worth = u128::from(self.worth());
        let scaled = (u128::from(amount) * worth).div_ceil(1u128 << shift);
        let bound = scaled + u128::from(self.slack());
        Some(u64::try_from(bound).unwrap_or(u64::MAX))
    }

    /// What the ceiling adds to the spot's line: two atoms in's worth and
    /// three atoms.
    const fn slack(self) -> u64 {
        let atom = self.worth().div_ceil(1u64 << self.shift());
        atom.saturating_mul(2).saturating_add(3)
    }
}

/// The most rungs a [`Ladder`] holds.
pub const LADDER_RUNGS: usize = 20;

/// The most rungs a [`Ladder`] goes down from where the spot answer is
/// all the vault holds.
const LADDER_DOWN: usize = 12;

/// A rung's impact under which the ladder stops going down: below it a
/// pool pays within a thousandth of its spot, which bounds it as well.
const LADDER_FLAT: f64 = 0.001;

/// The share of what its vault holds out past which the ladder stops
/// going up: past it the vault bounds the pool as well.
const LADDER_FULL: f64 = 0.98;

/// **What a bound by the rungs of a [`Ladder`] adds to it**, as a share. A
/// quote is not quite on a concave line: an order book fills whole lots, a
/// curve rounds to an atom, a price steps between two sizes, so that a rung
/// can lie under the line and the lines through it under a quote. The most
/// a recorded pool paid over them is 463 parts in a million
/// (`conformance/tests/ceilings.rs` holds every module to the bound).
const LADDER_SLACK: f64 = 0.001;

/// **What a pool pays for amounts in, with the impact of the swap**,
/// worked out once a state beside its [`Spot`]: its exact-in quotes at
/// `2^first`, `2^(first+1)`, … atoms in, `len` of them, each rounded up,
/// from where it pays a thousandth under its spot to where it pays
/// nearly all its vault holds. A market keeps one each side with the
/// state ([`Market::ladder`]).
///
/// A pool's answer grows with the amount in and its rate per atom
/// falls (each atom more is paid at a price the swap moved), so its
/// quotes lie under the line through any two rungs, outside the two
/// ([`Ladder::ceiling`]): between two rungs, under the lines of the
/// rungs on each side, and under the next rung. A pool whose rungs do
/// not fall so (a fee that falls with the amount), whose answer moves
/// with time, or that refuses a rung under the one its vault fills at,
/// has none, and its spot bounds it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ladder {
    first: u8,
    len: u8,
    out: [f32; LADDER_RUNGS],
}

impl Default for Ladder {
    fn default() -> Ladder {
        Ladder::NONE
    }
}

impl Ladder {
    /// No ladder: the spot bounds the pool.
    pub const NONE: Ladder = Ladder {
        first: 0,
        len: 0,
        out: [0.0; LADDER_RUNGS],
    };

    /// Whether it holds any rung.
    pub const fn known(&self) -> bool {
        self.len > 0
    }

    /// How many rungs it holds.
    pub const fn len(&self) -> usize {
        self.len as usize
    }

    /// The amount in of its first rung: 0 where it holds none.
    pub fn first_amount(&self) -> u64 {
        if self.len == 0 {
            0
        } else {
            1u64 << self.first
        }
    }

    /// Whether it holds no rung.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// **The ladder of `pool` for `input` in**, on `accounts` at `clock`,
    /// from its `spot` that way and what its vault of the other mint
    /// holds, `deep` (0: none named, no ladder).
    pub fn of(
        pool: &dyn Pool,
        accounts: &dyn Accounts,
        clock: &Clock,
        input: Address,
        spot: Spot,
        deep: u64,
    ) -> Ladder {
        if !spot.known() || spot == Spot::NOTHING || spot.moves() || deep == 0 {
            return Ladder::NONE;
        }
        let rate = spot.worth() as f64 / (1u64 << spot.shift()) as f64;
        if rate.is_nan() || rate <= 0.0 {
            return Ladder::NONE;
        }
        let quote = |shift: u32| -> Option<u64> {
            pool.quote(&dad_venue::Query {
                accounts,
                clock,
                input,
                amount: 1u64 << shift,
                mode: dad_venue::Mode::ExactIn,
                walk: dad_venue::Walk::WIDEST,
            })
            .ok()
            .map(|quoted| quoted.amount)
        };
        // The amount whose spot answer is all the vault holds: a swap of
        // it pays about half, on a pool of two reserves.
        let full = (deep as f64 / rate).log2().round();
        if !full.is_finite() {
            return Ladder::NONE;
        }
        let middle = full.clamp(0.0, 62.0) as u32;
        let mut rungs: Vec<(u32, u64)> = Vec::with_capacity(LADDER_RUNGS);
        // Down from it, to where the pool pays within a percent of its spot.
        let mut shift = middle;
        loop {
            let Some(paid) = quote(shift) else {
                return Ladder::NONE;
            };
            rungs.push((shift, paid));
            let flat = paid as f64 >= (1.0 - LADDER_FLAT) * rate * (1u64 << shift) as f64;
            if flat || shift == 0 || rungs.len() >= LADDER_DOWN {
                break;
            }
            shift -= 1;
        }
        rungs.reverse();
        // Up from it, to where it pays nearly all its vault holds or
        // refuses (past what it holds, or past what a walk reads).
        let mut shift = middle;
        while rungs.len() < LADDER_RUNGS && shift < 62 {
            if rungs
                .last()
                .is_some_and(|&(_, paid)| paid as f64 >= LADDER_FULL * deep as f64)
            {
                break;
            }
            shift += 1;
            match quote(shift) {
                Some(paid) => rungs.push((shift, paid)),
                None => break,
            }
        }
        // The rate per atom falls from the spot's along the rungs: the
        // slope of each line from the rung before no more than the one
        // before it, an atom of rounding allowed.
        let mut slope = rate * (1.0 + 1e-9);
        let mut before = (0.0f64, 0.0f64);
        for &(shift, paid) in &rungs {
            let at = ((1u64 << shift) as f64, paid as f64);
            let line = (at.1 - before.1) / (at.0 - before.0);
            if line > slope + 2.0 / (at.0 - before.0) || at.1 < before.1 {
                return Ladder::NONE;
            }
            slope = line;
            before = at;
        }
        let mut ladder = Ladder {
            first: rungs[0].0 as u8,
            len: rungs.len() as u8,
            out: [0.0; LADDER_RUNGS],
        };
        for (at, &(_, paid)) in rungs.iter().enumerate() {
            ladder.out[at] = up(paid as f64);
        }
        ladder
    }

    /// **The most a quote of `amount` in pays**, by the rungs: `None`
    /// where it holds none. Between two rungs the least of the next
    /// rung and the lines of the rungs on each side; under the first, the
    /// first rung and the line of the first two; past the last, the line
    /// of the last two (of the origin and the last, where it holds one).
    /// a thousandth and four atoms over them.
    pub fn ceiling(&self, amount: u64) -> Option<u64> {
        if self.len == 0 {
            return None;
        }
        let bound = chord_bound(self.first, &self.out[..self.len()], amount as f64);
        let bound = bound * (1.0 + LADDER_SLACK) + 4.0;
        Some(if bound >= u64::MAX as f64 {
            u64::MAX
        } else {
            bound.ceil() as u64
        })
    }
}

/// **The most a pool whose quotes are `out` at `2^first`, `2^(first+1)`,
/// … atoms in pays for `amount`**, its rate per atom falling with the
/// amount: between two rungs the least of the next rung and the lines of
/// the rungs on each side; under the first, the first and the line of the
/// first two; past the last, the line of the last two (of the origin and
/// the last, where there is one). No slack added.
fn chord_bound(first: u8, out: &[f32], x: f64) -> f64 {
    let len = out.len();
    let rung = |at: usize| ((1u64 << (first as usize + at)) as f64, f64::from(out[at]));
    let line = |a: (f64, f64), b: (f64, f64)| a.1 + (x - a.0) * (b.1 - a.1) / (b.0 - a.0);
    let shift = if x < 1.0 {
        0
    } else {
        x.log2().floor() as usize
    };
    let under = shift.checked_sub(first as usize).map(|at| at.min(len - 1));
    match under {
        None => {
            let first = rung(0);
            if len == 1 {
                first.1
            } else {
                first.1.min(line(first, rung(1)))
            }
        }
        Some(at) if at + 1 >= len => {
            let last = rung(len - 1);
            if len == 1 {
                x * last.1 / last.0
            } else {
                line(rung(len - 2), last).max(last.1)
            }
        }
        Some(at) => {
            let (low, high) = (rung(at), rung(at + 1));
            let before = if at == 0 { (0.0, 0.0) } else { rung(at - 1) };
            let mut most = high.1.min(line(before, low));
            if at + 2 < len {
                most = most.min(line(high, rung(at + 2)));
            }
            most.max(low.1)
        }
    }
}

/// **What some of a busy mint's pools with one neighbour pay at most, one
/// way**: per atom in, for any amount up to `2^shift` in, and what they
/// hold at most of the mint out, each rounded up. Nothing in it: all 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Side {
    pub rate: f32,
    pub deep: f32,
    pub shift: u8,
    /// What its pools pay at most, with the impact of the swap, for
    /// `2^first`, `2^(first+1)`, … atoms in, `len` of them ([`Ladder`]):
    /// none where no pool of it has a ladder.
    pub first: u8,
    pub len: u8,
    pub steps: [f32; SIDE_STEPS],
    /// How many pools it holds, up to 255: one, and its steps are its
    /// pool's quotes, bounded between them as [`Ladder::ceiling`] does.
    pub pools: u8,
}

/// The most amounts a [`Side`] holds what its pools pay at.
pub const SIDE_STEPS: usize = 12;

impl Side {
    /// No pool: pays nothing.
    pub const EMPTY: Side = Side {
        rate: 0.0,
        deep: 0.0,
        shift: 63,
        first: 0,
        len: 0,
        steps: [0.0; SIDE_STEPS],
        pools: 0,
    };

    /// One pool's: from its published spot ([`Spot`]) and what it holds of
    /// the mint out (0: its account names no vault, every amount).
    pub fn of(spot: Spot, deep: u64) -> Side {
        let deep = if deep == 0 {
            f32::INFINITY
        } else {
            up(deep as f64)
        };
        let side = |rate, shift| Side {
            rate,
            deep,
            shift,
            pools: 1,
            ..Side::EMPTY
        };
        if spot == Spot::NOTHING {
            return side(0.0, 63);
        }
        if !spot.known() {
            return side(f32::INFINITY, 0);
        }
        let rate = spot.worth() as f64 / (1u64 << spot.shift()) as f64;
        side(up(rate), spot.shift())
    }

    /// **One pool's with its ladder**: [`Side::of`], and what it pays at
    /// as many of its rungs as a side holds, from the first that pays a
    /// thousandth under its spot: under it the spot bounds the pool within
    /// that, and past the window its vault does.
    pub fn laddered(spot: Spot, deep: u64, ladder: &Ladder) -> Side {
        let mut side = Side::of(spot, deep);
        if ladder.known() && side.rate > 0.0 && side.rate.is_finite() {
            let rate = f64::from(side.rate);
            let len = ladder.len();
            let moved = (0..len)
                .find(|&at| {
                    let amount = (1u64 << (ladder.first as usize + at)) as f64;
                    f64::from(ladder.out[at]) < (1.0 - LADDER_FLAT) * rate * amount
                })
                .unwrap_or(0);
            let from = moved.min(len.saturating_sub(SIDE_STEPS));
            side.first = ladder.first + from as u8;
            side.len = (len - from).min(SIDE_STEPS) as u8;
            for at in 0..side.len as usize {
                side.steps[at] = ladder.out[from + at];
            }
        }
        side
    }

    /// Whether it bounds its pools as tightly as each pool's own bounds:
    /// none, or one pool with a known spot.
    pub fn single(&self) -> bool {
        self.pools == 0 || self.deep == 0.0 || (self.pools == 1 && self.rate.is_finite())
    }

    /// `side` beside the best pool and the rest: the best on its own.
    fn add(sides: &mut [Side; 2], side: Side) {
        if side.rate > sides[0].rate || sides[0].pools == 0 {
            sides[1] = sides[1].join(sides[0]);
            sides[0] = side;
        } else {
            sides[1] = sides[1].join(side);
        }
    }

    /// Two sides as one: the most of each, the least amount held to; what
    /// they pay with impact, the most of the two at each amount of the
    /// higher window.
    fn join(self, other: Side) -> Side {
        // None beside some: those, as tight as they were.
        if self.pools == 0 {
            return other;
        }
        if other.pools == 0 {
            return self;
        }
        let mut joined = Side {
            rate: self.rate.max(other.rate),
            deep: self.deep.max(other.deep),
            shift: self.shift.min(other.shift),
            pools: self.pools.saturating_add(other.pools),
            ..Side::EMPTY
        };
        if self.len > 0 || other.len > 0 {
            joined.first = match (self.len, other.len) {
                (0, _) => other.first,
                (_, 0) => self.first,
                // The deeper pools' window: under it they pay about their
                // spot, which bounds them as well.
                _ => self.first.max(other.first),
            };
            joined.len = SIDE_STEPS.min(63 - joined.first as usize) as u8;
            for at in 0..joined.len as usize {
                let amount = (1u64 << (joined.first as usize + at)) as f64;
                joined.steps[at] = up(self.ceiling(amount).max(other.ceiling(amount)));
            }
        }
        joined
    }

    /// **The most amount in whose [`Side::ceiling`] is no more than
    /// `over`**, worked out from each of its bounds, a little under:
    /// `f64::INFINITY` where no amount pays more than `over`. The ceiling
    /// grows with the amount, so that every amount under it pays no more.
    pub fn least_over(self, over: f64) -> f64 {
        if self.deep == 0.0 || f64::from(self.deep) <= over {
            return f64::INFINITY;
        }
        let limit = if self.shift >= 63 {
            f64::INFINITY
        } else {
            (1u64 << self.shift) as f64
        };
        let rate = f64::from(self.rate);
        // The spot's line, then what is held past the amount it holds to.
        let mut least = if !rate.is_finite() {
            0.0
        } else if rate <= 0.0 {
            limit
        } else {
            ((over - 2.0 * rate.ceil() - 4.0) / (rate * (1.0 + 1e-9))).clamp(0.0, limit)
        };
        if self.len > 0 {
            let over = (over - 4.0) / (1.0 + LADDER_SLACK);
            let step = |at: usize| {
                (
                    (1u64 << (self.first as usize + at)) as f64,
                    f64::from(self.steps[at]),
                )
            };
            let last = self.len as usize - 1;
            let mut steps = None;
            if step(0).1 > over {
                steps = Some(0.0);
            } else {
                for at in 0..last {
                    let (x, y) = step(at);
                    if step(at + 1).1 > over && y > 0.0 {
                        let from = (over * x / y).max(x);
                        if from < 2.0 * x {
                            steps = Some(from);
                            break;
                        }
                    }
                }
                if steps.is_none() {
                    let (x, y) = step(last);
                    steps = Some(if y > 0.0 {
                        (over * x / y).max(x)
                    } else {
                        f64::INFINITY
                    });
                }
            }
            least = least.max(steps.unwrap_or(f64::INFINITY));
        }
        least * (1.0 - 1e-9)
    }

    /// **The most `amount` in pays** ([`Spot::ceiling`]'s bound): past the
    /// amount the rate holds to, or with no rate, what is held. Where it
    /// holds what its pools pay with impact, no more than the next
    /// amount's and the rate of the one at or under it: a pool's rate per
    /// atom falls with the amount, so that both bound the most of its
    /// pools as they bound each.
    pub fn ceiling(self, amount: f64) -> f64 {
        if amount <= 0.0 || self.deep == 0.0 {
            return 0.0;
        }
        let deep = f64::from(self.deep);
        let limit = if self.shift >= 63 {
            f64::INFINITY
        } else {
            (1u64 << self.shift) as f64
        };
        let rate = f64::from(self.rate);
        let mut paid = if !rate.is_finite() || amount > limit {
            deep
        } else {
            (amount * rate * (1.0 + 1e-9) + 2.0 * rate.ceil() + 4.0).min(deep)
        };
        if self.len > 0 {
            let steps = &self.steps[..self.len as usize];
            let bound = if self.pools == 1 {
                // One pool: its quotes, bounded between them as its
                // ladder bounds them.
                chord_bound(self.first, steps, amount)
            } else {
                let step = |at: usize| {
                    (
                        (1u64 << (self.first as usize + at)) as f64,
                        f64::from(steps[at]),
                    )
                };
                let shift = amount.log2().floor();
                let at = shift - f64::from(self.first);
                let last = self.len as usize - 1;
                if at < 0.0 {
                    step(0).1
                } else if at as usize >= last {
                    let (x, y) = step(last);
                    amount * y / x
                } else {
                    let at = at as usize;
                    let (x, y) = step(at);
                    step(at + 1).1.min(amount * y / x)
                }
            };
            paid = paid.min(bound * (1.0 + LADDER_SLACK) + 4.0);
        }
        paid
    }
}

/// `value` as an `f32` no less than it.
fn up(value: f64) -> f32 {
    let near = value as f32;
    if f64::from(near) >= value {
        near
    } else {
        near.next_up()
    }
}

/// **A busy mint's rates** ([`Market::rates`]): its neighbours in their
/// numbers' order, apart, so that two lists are walked together reading
/// four bytes a neighbour, and each one's [`Rate`] at the same place.
///
/// Both are shared with the lists published before and after: a market that
/// publishes them again writes what moved and no more ([`Rates::put`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rates {
    pub ids: std::sync::Arc<Vec<MintId>>,
    pub rates: RateList,
}

/// How many rates go together in a [`RateList`].
const RATES_TOGETHER: usize = 32;

/// **Rates read by their places**, kept a few together: a copy of the list
/// shares them all, and one written to after writes again those beside it
/// alone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RateList(Vec<std::sync::Arc<[Rate]>>);

/// The rates of a [`RateList`] in their places' order.
pub type RateIter<'a> = std::iter::FlatMap<
    std::slice::Iter<'a, std::sync::Arc<[Rate]>>,
    std::slice::Iter<'a, Rate>,
    fn(&'a std::sync::Arc<[Rate]>) -> std::slice::Iter<'a, Rate>,
>;

impl RateList {
    fn of(rates: &[Rate]) -> RateList {
        RateList(rates.chunks(RATES_TOGETHER).map(Into::into).collect())
    }

    pub fn iter(&self) -> RateIter<'_> {
        self.0.iter().flat_map(|together| together.iter())
    }

    pub fn len(&self) -> usize {
        self.0
            .last()
            .map_or(0, |last| (self.0.len() - 1) * RATES_TOGETHER + last.len())
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::ops::Index<usize> for RateList {
    type Output = Rate;

    fn index(&self, place: usize) -> &Rate {
        &self.0[place / RATES_TOGETHER][place % RATES_TOGETHER]
    }
}

impl Rates {
    /// From rates in their neighbours' order.
    pub fn of(rates: Vec<Rate>) -> Rates {
        Rates {
            ids: std::sync::Arc::new(rates.iter().map(|rate| rate.other).collect()),
            rates: RateList::of(&rates),
        }
    }

    /// **The rates of the neighbours that moved put in their places**, in
    /// the neighbours' order, each once: `None`, a neighbour no more. The
    /// lists are written again from the first neighbour that came or went,
    /// which is answered: every one under it is at the place it was.
    pub fn put(&mut self, moved: &[(MintId, Option<Rate>)]) -> Option<MintId> {
        let mut others = Vec::new();
        for (other, rate) in moved {
            match (self.ids.binary_search(other), rate) {
                (Ok(at), Some(rate)) => {
                    let together = &mut self.rates.0[at / RATES_TOGETHER];
                    std::sync::Arc::make_mut(together)[at % RATES_TOGETHER] = *rate;
                }
                (Ok(at), None) | (Err(at), Some(_)) => others.push((at, *other, *rate)),
                (Err(_), None) => {}
            }
        }
        let &(first, from, _) = others.first()?;
        let kept = first / RATES_TOGETHER;
        let mut tail = Vec::new();
        let mut at = kept * RATES_TOGETHER;
        for (place, other, rate) in others {
            tail.extend((at..place).map(|at| self.rates[at]));
            at = place;
            match rate {
                Some(rate) => tail.push(Rate { other, ..rate }),
                None => at += 1,
            }
        }
        tail.extend((at..self.rates.len()).map(|at| self.rates[at]));
        let ids = std::sync::Arc::make_mut(&mut self.ids);
        ids.truncate(kept * RATES_TOGETHER);
        ids.extend(tail.iter().map(|rate| rate.other));
        self.rates.0.truncate(kept);
        self.rates.0.extend(RateList::of(&tail).0);
        Some(from)
    }
}

/// **What a busy mint's pools with one neighbour pay at most, each way**
/// ([`Market::rates`]): the pool that pays most per atom on its own, and
/// the rest as one ([`Side`]), so that a pool of dust at a price far from
/// the others' is held to what it holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rate {
    /// The neighbour.
    pub other: MintId,
    /// The mint in, the neighbour out: the best pool, then the rest.
    pub out: [Side; 2],
    /// The neighbour in, the mint out.
    pub back: [Side; 2],
}

impl Rate {
    /// No pool yet.
    pub const fn empty(other: MintId) -> Rate {
        Rate {
            other,
            out: [Side::EMPTY; 2],
            back: [Side::EMPTY; 2],
        }
    }

    /// One more pool: its spot out and back, what it holds of the mint and
    /// of the neighbour.
    pub fn join(&mut self, out: Spot, back: Spot, deep_mint: u64, deep_other: u64) {
        self.join_laddered(
            (out, &Ladder::NONE),
            (back, &Ladder::NONE),
            deep_mint,
            deep_other,
        );
    }

    /// [`Rate::join`], with the pool's ladders out and back
    /// ([`Side::laddered`]).
    pub fn join_laddered(
        &mut self,
        (out, out_ladder): (Spot, &Ladder),
        (back, back_ladder): (Spot, &Ladder),
        deep_mint: u64,
        deep_other: u64,
    ) {
        Side::add(&mut self.out, Side::laddered(out, deep_other, out_ladder));
        Side::add(&mut self.back, Side::laddered(back, deep_mint, back_ladder));
    }

    /// **The pools of `more` too**, other pools with the same neighbour:
    /// the best of both on its own, and the rest as one. It bounds them as
    /// it would joined one by one.
    pub fn join_rate(&mut self, more: &Rate) {
        for side in more.out {
            Side::add(&mut self.out, side);
        }
        for side in more.back {
            Side::add(&mut self.back, side);
        }
    }

    /// **What the pools pay one way, as tightly as their own bounds**:
    /// [`Rate::out_ceiling`] (`out`), else [`Rate::back_ceiling`], rounded
    /// up, where every side that way holds one pool with a known spot
    /// ([`Side::single`]); `None` elsewhere, and a search reads the pools.
    pub fn leg_ceiling(&self, out: bool, amount: u64) -> Option<u64> {
        let sides = if out { &self.out } else { &self.back };
        if !sides.iter().all(Side::single) {
            return None;
        }
        let bound = if out {
            self.out_ceiling(amount as f64)
        } else {
            self.back_ceiling(amount as f64)
        };
        Some(if bound >= u64::MAX as f64 {
            u64::MAX
        } else {
            bound.ceil() as u64
        })
    }

    /// **What its pools pay one way at most**, as one bound: [`Rate::out_ceiling`]
    /// (`out`), else [`Rate::back_ceiling`], rounded up, whatever its
    /// sides hold; no tighter than [`Rate::leg_ceiling`], and read with no
    /// pool's arithmetic.
    pub fn leg_bound(&self, out: bool, amount: u64) -> u64 {
        let bound = if out {
            self.out_ceiling(amount as f64)
        } else {
            self.back_ceiling(amount as f64)
        };
        if bound >= u64::MAX as f64 || bound.is_nan() {
            u64::MAX
        } else {
            bound.ceil() as u64
        }
    }

    /// **The most any of its pools holds of the mint out**, one way
    /// (`out`: of the neighbour), rounded up; `u64::MAX` where one names no
    /// vault.
    pub fn leg_depth(&self, out: bool) -> u64 {
        let sides = if out { &self.out } else { &self.back };
        let deep = f64::from(sides[0].deep.max(sides[1].deep));
        if deep.is_finite() && deep < u64::MAX as f64 {
            deep.ceil() as u64
        } else {
            u64::MAX
        }
    }

    /// **The most `amount` of the mint pays of the neighbour** through its
    /// pools.
    pub fn out_ceiling(&self, amount: f64) -> f64 {
        self.out[0].ceiling(amount).max(self.out[1].ceiling(amount))
    }

    /// **The most of the neighbour whose [`Rate::back_ceiling`] is no
    /// more than `over`** ([`Side::least_over`]): `f64::INFINITY` where
    /// none pays more.
    pub fn back_least(&self, over: f64) -> f64 {
        self.back[0]
            .least_over(over)
            .min(self.back[1].least_over(over))
    }

    /// **The most `amount` of the neighbour pays of the mint** through its
    /// pools.
    pub fn back_ceiling(&self, amount: f64) -> f64 {
        self.back[0]
            .ceiling(amount)
            .max(self.back[1].ceiling(amount))
    }
}

/// **The middles of two busy mints** ([`Market::middles_of`]): every
/// neighbour both have, in their numbers' order, each with its place in
/// either mint's rates, worked out by a market when it publishes the
/// rates, so that a search between the two reads the common neighbours
/// and their rates and walks no list.
#[derive(Debug, Clone, Default)]
pub struct Middles {
    /// The rates of the mint of the smaller number, and of the other.
    pub low: std::sync::Arc<Rates>,
    pub high: std::sync::Arc<Rates>,
    /// Each common neighbour's place in `low` and in `high`, and the
    /// neighbours, in their numbers' order.
    pub places: std::sync::Arc<Vec<(u32, u32)>>,
    pub ids: std::sync::Arc<Vec<MintId>>,
}

impl Middles {
    /// **The middles of `low`'s rates and `high`'s**: the shorter list
    /// walked, each neighbour found in the longer by galloping on their
    /// numbers.
    pub fn of(low: std::sync::Arc<Rates>, high: std::sync::Arc<Rates>) -> Middles {
        Middles::default().again(low, high, Some(MintId(0)))
    }

    /// **The middles of the same two mints on rates published since**, as
    /// [`Middles::of`]: `from`, the first neighbour that came or went in
    /// either ([`Rates::put`]), from which the lists are walked; none, and
    /// every place is the one it was.
    pub fn again(
        &self,
        low: std::sync::Arc<Rates>,
        high: std::sync::Arc<Rates>,
        from: Option<MintId>,
    ) -> Middles {
        let Some(from) = from else {
            return Middles {
                low,
                high,
                places: self.places.clone(),
                ids: self.ids.clone(),
            };
        };
        let kept = self.ids.partition_point(|&x| x < from);
        let mut places = self.places[..kept].to_vec();
        let mut ids = self.ids[..kept].to_vec();
        let low_from = low.ids.partition_point(|&x| x < from);
        let high_from = high.ids.partition_point(|&x| x < from);
        let low_shorter = low.ids.len() - low_from <= high.ids.len() - high_from;
        let ((short, first), (long, mut at)) = if low_shorter {
            ((&low.ids, low_from), (&high.ids, high_from))
        } else {
            ((&high.ids, high_from), (&low.ids, low_from))
        };
        for (place, &x) in short.iter().enumerate().skip(first) {
            let mut step = 1;
            let mut hi = at;
            while hi < long.len() && long[hi] < x {
                at = hi + 1;
                hi += step;
                step *= 2;
            }
            let hi = hi.min(long.len());
            at += long[at..hi].partition_point(|&y| y < x);
            if at >= long.len() {
                break;
            }
            if long[at] != x {
                continue;
            }
            places.push(if low_shorter {
                (place as u32, at as u32)
            } else {
                (at as u32, place as u32)
            });
            ids.push(x);
        }
        Middles {
            low,
            high,
            places: std::sync::Arc::new(places),
            ids: std::sync::Arc::new(ids),
        }
    }

    /// **The rates of the common neighbour `x`**, in `low` and in `high`:
    /// `None` where it is not one.
    pub fn of_middle(&self, x: MintId) -> Option<(&Rate, &Rate)> {
        let at = self.ids.binary_search(&x).ok()?;
        let (_, low, high) = self.at(at);
        Some((low, high))
    }

    /// The common neighbour at `at` and its rates in `low`'s and `high`'s.
    pub fn at(&self, at: usize) -> (MintId, &Rate, &Rate) {
        let (l, h) = self.places[at];
        let low = &self.low.rates[l as usize];
        (low.other, low, &self.high.rates[h as usize])
    }

    /// What it is counted at, beside the rates it holds: its places.
    pub fn bytes(&self) -> u64 {
        (self.places.capacity() * size_of::<(u32, u32)>()
            + self.ids.capacity() * size_of::<MintId>()) as u64
    }
}

/// **What a search reads.** See the [module](self).
///
/// Every list a market writes into is the caller's, cleared first; every
/// order is the fixed one; a number a market answers for a mint or a pool
/// it never gave is answered as for one it no longer holds.
pub trait Market {
    /// A reader's hold on one pool state.
    type Pin<'m>: Pinned
    where
        Self: 'm;

    /// The number of the mint at `key`, where the market holds a pool of
    /// it or was asked for it lately.
    fn mint(&self, key: &Address) -> Option<MintId>;

    /// What the market knows of the mint. A mint it does not hold answers
    /// the default address and a refusal.
    fn mint_info(&self, mint: MintId) -> MintInfo;

    /// The address of the mint: [`MintInfo::key`], read with nothing else.
    fn mint_key(&self, mint: MintId) -> Address {
        self.mint_info(mint).key
    }

    /// **The pools of a mint**, written into `out` in the fixed order: how
    /// many. None for a busy mint ([`BUSY`]) or a hub, whose pools are
    /// read from their other mints or by the pair.
    ///
    /// Every pool the market holds whose module opened it, whatever its
    /// status but [`Status::Refused`]: a pool that trades, one whose
    /// account says it stopped ([`Status::Stopped`]), one that misses an
    /// account ([`Status::Missing`]), one an account of which is not on
    /// chain ([`Status::Absent`]) or is behind the gate; and a
    /// stand-in, a pool whose account names its mints and whose module
    /// could not open it yet for an account it does not hold, missing
    /// that account (see the [module](self)). A pool whose module refuses
    /// its bytes is in no list; a pool whose own account is not on chain
    /// is not held at all, in a list or by its number.
    fn edges(&self, mint: MintId, out: &mut Edges) -> usize;

    /// **The pools between `a` and `b`**, written into `out` in the fixed
    /// order, each edge's `other` being `b`: how many. Busy mints or not.
    /// The pools of [`Market::edges`]: none refused, none absent.
    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize;

    /// **The pools of a pair that pay most** for `input`, one of the two,
    /// at the amount of `band` on the ladder ([`RANK_AMOUNTS`]), written
    /// into `out` most first, ties in the fixed order: how many, at most
    /// [`TOP`]. None for a pair of fewer than [`RANKED`] pools, a band
    /// past the ladder, or an input that is not of the pair. Ranked among
    /// the pools of [`Market::pair`], none refused, none absent; a pool
    /// that does not price at that amount is in no rank of it. A rank is
    /// kept from one ranking to the next, past the ask that made it: its
    /// numbers are hints, which may name a pool that left or, once its
    /// number is given again, another pool. A search takes from them only
    /// the pools the pair's own list, read in its ask, still holds.
    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize;

    /// **The mints `mint` has a pool with, deepest first**, written into
    /// `out`: how many, as many as `out` has places for, of every
    /// neighbour the mint has, busy or not. A list of [`Market::degree`]
    /// places holds them all. A market keeps a busy mint's list whole: a
    /// search reads past any depth for a middle that touches the other end
    /// of its pair. A neighbour is as deep as the most any of its pools
    /// with `mint` holds of `mint`, in the vault the pool's account names
    /// (none named: nothing); ties in the order of the neighbours'
    /// addresses, as bytes.
    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize;

    /// **Every neighbour of `mint`, in no order the search relies on**:
    /// [`Market::near`] where a market keeps no quicker read, which reads
    /// no pool's depth to sort them; as many as `out` holds.
    fn near_any(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.near(mint, out)
    }

    /// **What `pool` holds of `mint`**, in the vault the pool's account
    /// names for it, as its state was published: the depth
    /// [`Market::near`] ranks a neighbour by, for one pool. Nothing where
    /// its account names no vault for it, where `mint` is not one of its
    /// two, or where the market does not hold the pool. What a caller
    /// lists a pair's pools by, deepest first, ties in the fixed order; a
    /// market that does not say answers nothing for every pool, and such
    /// a list stays in the fixed order.
    fn depth(&self, _pool: PoolId, _mint: MintId) -> u64 {
        0
    }

    /// **What `pool` pays at most for `input` in, as its state was
    /// published** ([`Spot`]): [`Spot::NONE`] where the market keeps none,
    /// `input` is not one of its mints, or it does not hold the pool; a
    /// search then reads the pool.
    fn spot(&self, _pool: PoolId, _input: MintId) -> Spot {
        Spot::NONE
    }

    /// **What `pool` pays for `input` in with the impact of the swap, as
    /// its state was published** ([`Ladder`]): [`Ladder::NONE`] where the
    /// market keeps none, and its spot bounds it.
    fn ladder(&self, _pool: PoolId, _input: MintId) -> Ladder {
        Ladder::NONE
    }

    /// **The middles of the busy mints `a` and `b`** ([`Middles`]), the
    /// smaller number's rates `low`: `None` where the market keeps none,
    /// and a search walks the two mints' rates.
    fn middles_of(&self, _a: MintId, _b: MintId) -> Option<std::sync::Arc<Middles>> {
        None
    }

    /// **Whether it keeps any ladder** ([`Market::ladder`]): where not, a
    /// search asks for none.
    fn keeps_ladders(&self) -> bool {
        false
    }

    /// **What a busy mint's pools with each neighbour pay at most, each
    /// way** ([`Rate`]), sorted by the neighbour's number, as the market
    /// last kept them: `None` where it keeps none (a mint that is not
    /// busy, or a market that does not), and a search reads the pools.
    fn rates(&self, _mint: MintId) -> Option<std::sync::Arc<Rates>> {
        None
    }

    /// **How many pools the mint has**: the pools [`Market::edges`] lists,
    /// counted for a busy mint and a hub as for any other, though their
    /// lists are not read. What a search compares to take the side of a
    /// pair with fewer pools, to pass over a middle with one pool, and to
    /// order the coins a mint's pools are quoted in. A mint the market
    /// does not hold has none.
    fn degree(&self, mint: MintId) -> usize;

    /// The hubs, the mints most routes cross, as the settings name them:
    /// the first three the core ones.
    fn hubs(&self) -> &[MintId];

    /// **The state of a pool**, held whole while the hold lasts.
    fn pool(&self, at: PoolId) -> Option<Self::Pin<'_>>;

    /// **Holds `pools`, about to be priced with `amount` of `from`**: each
    /// in its place of `pins`, which comes empty, [`HELD`] at most. A market that keeps its
    /// states in memory reaches for what their quotes read, so that it is
    /// fetched together and not a line after another, and holds the states
    /// it can as [`Market::pool`] would. A place left empty is a pool to be
    /// asked for when it is priced: the default leaves all.
    fn hold<'m>(
        &'m self,
        _pools: &[PoolId],
        _from: MintId,
        _amount: u64,
        _pins: &mut Pins<Self::Pin<'m>>,
    ) {
    }

    /// **Where a search of this market may be run ahead of, now**
    /// ([`Ahead`]): `None` where nobody runs ahead of one, or the market
    /// has no thread to spare for it. A search asks as it comes to each
    /// part of its tiers until it opens a job, and answers the same either
    /// way.
    fn ahead(&self) -> Option<&Ahead> {
        None
    }

    /// A search opened a job ([`Ahead::open`]): the market wakes who runs
    /// ahead, and waits for nobody.
    fn ahead_opened(&self) {}

    /// Whether every pool of the mint at `key` was looked for: by address,
    /// as a mint the market does not number yet can be asked about.
    fn looked(&self, mint: &Address) -> Looked;

    /// **The last state a pool of the pair priced on before it stopped
    /// trading**, while the pair has no other market: what the impact of a
    /// trade of the pair is measured against.
    fn stopped(&self, a: MintId, b: MintId) -> Option<Self::Pin<'_>>;

    /// Whether the mint's pair is moving from a pool that stopped to its
    /// successor: a route through it is served only on the stopped pool's
    /// price, and flagged.
    fn migrating(&self, mint: MintId) -> bool;

    /// A number that moves whenever a pool of the mint comes, goes or
    /// changes status: what was found for the mint holds while it does not
    /// move. A market publishes a mint's lists before its epoch: a reader
    /// that loads the new number reads the lists it numbers. Behind the
    /// gate ([`Status::Gated`]) is the exception: a market may say it of a
    /// pool when asked, from what it holds and how far it follows the
    /// chain, and move no epoch; a caller that keeps what it found by the
    /// epoch reads the status of the pools it serves from.
    fn epoch(&self, mint: MintId) -> u32;

    /// The chain's clock, as last read: `None` where none is held yet,
    /// and no quote is priced.
    fn clock(&self) -> Option<Clock>;

    /// The newest slot the market holds.
    fn head(&self) -> u64;

    /// A quote used the pool: what orders the pools a market forgets. One
    /// store, never a wait.
    fn used(&self, pool: PoolId);

    /// **A reader begins an ask** ([`Reading`]): until it ends it
    /// ([`Market::read_done`] with what this answered), every number of a
    /// pool the market answers it names that pool or none, never another,
    /// however long the ask runs and however many pools come and go
    /// meanwhile. A market that gives a number to another pool once its
    /// own is let go waits, before it gives one again, for every reader
    /// that began before that pool was let go; it never waits for a
    /// reader, and a reader never waits for it.
    ///
    /// No market has this for nothing: each says what an ask is for it.
    /// One that gives no number twice counts nothing, and says so; one
    /// that answers from another market passes both calls on to it, as it
    /// passes [`Market::pool`], or that market counts no ask made through
    /// it and gives a number again under a reader that holds it.
    fn read_begin(&self) -> u64;

    /// **A reader's ask ends**: `begun` is what [`Market::read_begin`]
    /// answered it, once for each begin.
    fn read_done(&self, begun: u64);
}

/// **One ask's hold on the numbers of a market** ([`Market::read_begin`]):
/// while it lasts, a number of a pool the market answered names that
/// pool or none. A search holds one from its first read to its answer;
/// a caller that reads numbers of the market itself and pins them in the
/// same ask holds one around both. No allocation, no lock: what a market
/// counts its readers with.
pub struct Reading<'m, M: Market + ?Sized> {
    market: &'m M,
    begun: u64,
}

impl<'m, M: Market + ?Sized> Reading<'m, M> {
    /// The ask begins on `market`.
    pub fn new(market: &'m M) -> Reading<'m, M> {
        Reading {
            begun: market.read_begin(),
            market,
        }
    }
}

impl<M: Market + ?Sized> Drop for Reading<'_, M> {
    fn drop(&mut self) {
        self.market.read_done(self.begun);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_testkit::accounts::{address, Chain, Mint as KitMint};
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

    /// Made-up addresses whose texts cover the alphabet at every place.
    fn addresses() -> Vec<Address> {
        (0..2_000u32)
            .map(|n| {
                let mut bytes = [0u8; 32];
                for (at, byte) in bytes.iter_mut().enumerate() {
                    *byte = (n.wrapping_mul(2_654_435_761).rotate_left(at as u32 % 32) >> 7) as u8
                        ^ (at as u8).wrapping_mul(n as u8 | 1);
                }
                Address::new_from_array(bytes)
            })
            .collect()
    }

    /// The order of a text as it is defined: each of its first characters
    /// looked for in the alphabet, the least digit where it is not there.
    fn order_by_the_alphabet(text: &[u8]) -> u32 {
        (0..ORDER_CHARS).fold(0, |packed, at| {
            let digit = text
                .get(at)
                .and_then(|byte| ALPHABET.iter().position(|letter| letter == byte))
                .unwrap_or(0);
            packed * 58 + digit as u32
        })
    }

    /// **The table of digits is the alphabet's**: every byte at every
    /// place of a text packs as the alphabet says, a byte outside it as
    /// the least digit, and a short text as one padded with the least.
    #[test]
    fn the_order_of_a_text_reads_each_character_s_place_in_the_alphabet() {
        for (place, letter) in ALPHABET.iter().enumerate() {
            assert_eq!(DIGITS[*letter as usize] as usize, place);
        }
        let outside = (0..=255u8).filter(|byte| !ALPHABET.contains(byte));
        assert_eq!(outside.clone().count(), 256 - 58);
        assert!(outside.clone().all(|byte| DIGITS[byte as usize] == 0));
        // Every byte the text of a str can hold, at every place.
        for byte in 0..=127u8 {
            for at in 0..=ORDER_CHARS {
                let mut text = *b"zzzzzz";
                text[at] = byte;
                let text = std::str::from_utf8(&text).unwrap();
                assert_eq!(
                    order(text),
                    order_by_the_alphabet(text.as_bytes()),
                    "{byte} at {at}"
                );
            }
        }
        for text in ["", "z", "zz", "2zz", "ABCD"] {
            assert_eq!(
                order(text),
                order_by_the_alphabet(text.as_bytes()),
                "{text}"
            );
        }
        for key in addresses() {
            let text = key.to_string();
            assert_eq!(
                order(&text),
                order_by_the_alphabet(text.as_bytes()),
                "{text}"
            );
        }
    }

    #[test]
    fn the_order_of_two_texts_is_their_packed_prefix_then_the_text() {
        assert_eq!(order("11111"), 0);
        assert_eq!(order("11112"), 1);
        assert_eq!(order("1111z"), 57);
        assert_eq!(order("11121"), 58);
        assert_eq!(order("zzzzz"), 58u32.pow(5) - 1);
        // Past the fifth character the text decides.
        assert_eq!(order("ABCDE1"), order("ABCDEz"));
        assert_eq!(
            text_order((order("ABCDE1"), "ABCDE1"), (order("ABCDEz"), "ABCDEz")),
            Ordering::Less
        );
        let texts: Vec<String> = addresses().iter().map(Address::to_string).collect();
        let mut ties = 0;
        for a in &texts {
            for b in texts.iter().step_by(7) {
                let (x, y) = (order(a), order(b));
                if x != y {
                    assert_eq!(x.cmp(&y), a.as_str().cmp(b.as_str()), "{a} {b}");
                } else {
                    ties += 1;
                }
                assert_eq!(
                    text_order((x, a), (y, b)),
                    a.as_str().cmp(b.as_str()),
                    "{a} {b}"
                );
            }
        }
        // Each text ties with itself, and with few others.
        assert!(ties < texts.len() * 2, "{ties} ties");
    }

    #[test]
    fn a_mint_is_read_with_its_program_its_fee_and_its_guards() {
        let plain = address("plain mint");
        let taxed = address("taxed mint");
        let paused = address("paused mint");
        let missing = address("missing mint");
        let gone = address("gone mint");
        let mut chain = Chain::new();
        chain.put(plain, KitMint::spl(6).account());
        chain.put(taxed, KitMint::token_2022(9).with_fee(250, 1_000).account());
        chain.put(paused, KitMint::token_2022(2).pausable(true).account());
        chain.gone(gone);

        let read = MintInfo::read(&chain, plain);
        assert_eq!(read.key, plain);
        let mint = read.mint.unwrap();
        assert_eq!(
            (mint.program, mint.decimals, mint.transfer_fee),
            (TOKEN_PROGRAM, 6, None)
        );
        assert!(!mint.guards.guarded);

        let mint = Mint::read(&chain, &taxed).unwrap();
        assert_eq!((mint.program, mint.decimals), (TOKEN_2022_PROGRAM, 9));
        let fee = mint.transfer_fee.expect("its transfers withhold");
        assert_eq!(fee.newer.transfer_fee_basis_points, 250);
        assert_eq!(fee.newer.maximum_fee, 1_000);

        let mint = Mint::read(&chain, &paused).unwrap();
        assert!(mint.guards.paused && mint.guards.blocks_transfer());
        assert_eq!(mint.transfer_fee, None);

        assert_eq!(Mint::read(&chain, &missing), Err(Refusal::NotHeld(missing)));
        assert_eq!(Mint::read(&chain, &gone), Err(Refusal::Absent(gone)));
        // Bytes that are not a token program's mint.
        let mut chain = chain.clone();
        chain.put(
            plain,
            dad_testkit::accounts::account(address("someone"), vec![0; 82], 1),
        );
        assert!(matches!(
            Mint::read(&chain, &plain),
            Err(Refusal::Degenerate(_))
        ));
    }

    /// A pool of the kit's vaults that pays three thousandths more a slot
    /// after the kit's clock and as before from the slot after that, and
    /// whose fees' rounding leaves a small swap `small` atoms.
    struct Stepping {
        pool: std::sync::Arc<dyn Pool>,
        small: u64,
    }

    impl Stepping {
        fn stepped(q: &dad_venue::Query<'_>, paid: u64) -> u64 {
            let next = q.clock.slot == dad_testkit::CLOCK.slot + 1;
            paid + if next { paid / 1_000 * 3 } else { 0 }
        }
    }

    impl Pool for Stepping {
        fn info(&self) -> &'static dad_venue::Info {
            self.pool.info()
        }

        fn key(&self) -> Address {
            self.pool.key()
        }

        fn pair(&self) -> dad_venue::Pair {
            self.pool.pair()
        }

        fn reads(
            &self,
            input: &Address,
            walk: dad_venue::Walk,
            accounts: &dyn Accounts,
        ) -> Vec<Address> {
            self.pool.reads(input, walk, accounts)
        }

        fn quote(&self, q: &dad_venue::Query<'_>) -> Result<dad_venue::Quoted, Refusal> {
            let mut quoted = self.pool.quote(q)?;
            quoted.amount = Stepping::stepped(q, quoted.amount);
            Ok(quoted)
        }

        fn at_spot(&self, q: &dad_venue::Query<'_>) -> Result<u64, Refusal> {
            Ok(Stepping::stepped(q, self.pool.at_spot(q)?))
        }

        fn small_trade_bound(&self, _: &dad_venue::Query<'_>) -> u64 {
            self.small
        }

        fn quotes_exact_out(&self, _: &Address) -> bool {
            false
        }

        fn leg(
            &self,
            req: &dad_venue::LegReq,
            accounts: &dyn Accounts,
            clock: &Clock,
        ) -> Result<dad_venue::Leg, dad_venue::Decline> {
            self.pool.leg(req, accounts, clock)
        }
    }

    /// A price that steps up for one slot is under the state's ceiling: it
    /// is read a slot on, moves, and leaves the pool no ladder. A fee whose
    /// rounding is worth more than the ceiling adds leaves it no bound.
    #[test]
    fn a_ceiling_holds_a_slot_on_and_a_fee_past_it_has_none() {
        use dad_testkit::{vaults::VaultsSpec, CLOCK, KIT_VAULTS};
        use dad_venue::Venue as _;
        let (a, b) = (address("stepping a"), address("stepping b"));
        let mut chain = Chain::default();
        let spec = VaultsSpec::new(address("stepping pool"), a, b, [1 << 40, 1 << 41]);
        spec.put(&mut chain);
        let pool = |small| Stepping {
            pool: KIT_VAULTS.open(&spec.candidate(), &chain).unwrap(),
            small,
        };
        let next = Clock {
            slot: CLOCK.slot + 1,
            ..CLOCK
        };
        let stepping = pool(0);
        let spot = Spot::of(&stepping, &chain, &CLOCK, a);
        assert!(spot.known() && spot.moves());
        for shift in 10..50 {
            let quoted = stepping.quote(&dad_venue::Query {
                accounts: &chain,
                clock: &next,
                input: a,
                amount: 1 << shift,
                mode: dad_venue::Mode::ExactIn,
                walk: dad_venue::Walk::WIDEST,
            });
            let ceiling = spot.ceiling(1 << shift).unwrap();
            assert!(quoted.unwrap().amount <= ceiling, "2^{shift}");
        }
        let ladder = Ladder::of(&stepping, &chain, &CLOCK, a, spot, 1 << 41);
        assert_eq!(ladder, Ladder::NONE);

        assert!(Spot::of(&pool(spot.slack()), &chain, &CLOCK, a).known());
        let past = pool(spot.slack() + 1);
        assert_eq!(Spot::of(&past, &chain, &CLOCK, a), Spot::NONE);
    }

    #[test]
    fn the_ladder_is_sixteen_cubed_to_sixteen_to_the_thirteenth() {
        assert_eq!(RANK_AMOUNTS[0], 4_096);
        assert_eq!(RANK_AMOUNTS[10], 16u64.pow(13));
        assert!(RANK_AMOUNTS.windows(2).all(|w| w[1] == w[0] * 16));
    }

    /// Numbers that repeat from run to run.
    fn numbers(mut at: u64) -> impl FnMut(u64) -> u64 {
        move |under| {
            at = at.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (at >> 33) % under
        }
    }

    /// **Rates put in their places are the rates listed whole, and the
    /// middles worked out on from them those worked out whole**, whoever
    /// came, went or moved; a list published before is not written to.
    #[test]
    fn rates_and_middles_put_on_are_those_made_whole() {
        let mut next = numbers(7);
        let rate = |other: u32, deep: u64| {
            let mut rate = Rate::empty(MintId(other));
            rate.join(Spot::NONE, Spot::NONE, deep, deep + 1);
            rate
        };
        let mut books = [(); 2].map(|()| std::collections::BTreeMap::<MintId, Rate>::new());
        let mut lists = [(); 2].map(|()| std::sync::Arc::new(Rates::default()));
        let mut middles = Middles::of(lists[0].clone(), lists[1].clone());
        for round in 0..400 {
            let side = next(2) as usize;
            let mut moved = std::collections::BTreeMap::new();
            for _ in 0..next(12) {
                // Most of those that come have the last numbers.
                let other = match next(3) {
                    0 => 1_000 + round,
                    _ => next(1_000) as u32,
                };
                let now = (next(4) > 0).then(|| rate(other, 1 + next(1 << 30)));
                moved.insert(MintId(other), now);
            }
            for (other, now) in &moved {
                match now {
                    Some(rate) => books[side].insert(*other, *rate),
                    None => books[side].remove(other),
                };
            }
            let moved: Vec<_> = moved.into_iter().collect();
            let before = lists[side].clone();
            let copy = Rates::of(before.rates.iter().copied().collect());
            let mut after = Rates::clone(&before);
            let from = after.put(&moved);
            let whole = Rates::of(books[side].values().copied().collect());
            assert_eq!(after, whole, "round {round}");
            assert_eq!(after.rates.len(), whole.ids.len());
            assert_eq!(*before, copy, "the list published before");
            lists[side] = std::sync::Arc::new(after);
            middles = middles.again(lists[0].clone(), lists[1].clone(), from);
            let whole = Middles::of(lists[0].clone(), lists[1].clone());
            assert_eq!((&middles.places, &middles.ids), (&whole.places, &whole.ids));
            for (at, &x) in middles.ids.iter().enumerate() {
                let (id, low, high) = middles.at(at);
                assert_eq!((id, low.other, high.other), (x, x, x));
                assert_eq!((low, high), (&books[0][&x], &books[1][&x]));
            }
        }
        assert!(middles.ids.len() > 50);
    }

    /// **Pools summed a few together and then as one pay no more than the
    /// sums say**, each at each amount, and the sums are no looser than the
    /// pools joined one by one by more than a part in a hundred.
    #[test]
    fn sums_of_pools_joined_bound_every_pool() {
        let mut next = numbers(11);
        for round in 0..60 {
            let pools: Vec<(Spot, Ladder, u64)> = (0..1 + next(200))
                .map(|_| {
                    let worth = (1 << 40) + next(1 << 34) * (1 + next(40));
                    let deep = 1 << (20 + next(25));
                    // What a pool with `deep` of the mint out pays.
                    let (first, len) = (10 + next(12) as u8, LADDER_RUNGS as u8);
                    let price = worth as f64 / (1u64 << 40) as f64;
                    let mut out = [0.0; LADDER_RUNGS];
                    for (at, out) in out.iter_mut().enumerate() {
                        let amount = (1u64 << (first as usize + at)) as f64 * price;
                        *out = up(amount * deep as f64 / (amount + deep as f64));
                    }
                    let ladder = match next(5) {
                        0 => Ladder::NONE,
                        _ => Ladder { first, len, out },
                    };
                    (Spot::new(worth, 40, false), ladder, deep)
                })
                .collect();
            let sum = |pools: &[(Spot, Ladder, u64)]| {
                let mut rate = Rate::empty(MintId(1));
                for (spot, ladder, deep) in pools {
                    rate.join_laddered((*spot, ladder), (*spot, ladder), *deep, *deep);
                }
                rate
            };
            let whole = sum(&pools);
            let mut rate = Rate::empty(MintId(1));
            for some in pools.chunks(32) {
                rate.join_rate(&sum(some));
            }
            for shift in 0..50 {
                for amount in [1u64 << shift, (1 << shift) + next(1 << shift)] {
                    let amount = amount as f64;
                    let bound = rate.out_ceiling(amount);
                    for (spot, _, deep) in &pools {
                        let price = spot.worth() as f64 / (1u64 << 40) as f64;
                        let deep = *deep as f64;
                        let pool = amount * price * deep / (amount * price + deep);
                        assert!(pool <= bound * (1.0 + 1e-6), "{round}: {pool} over {bound}");
                    }
                    let one_by_one = whole.out_ceiling(amount);
                    assert!(
                        bound <= one_by_one * 1.01 + 8.0,
                        "{round}: {bound} for {amount}, one by one {one_by_one}"
                    );
                    assert_eq!(rate.back_ceiling(amount), bound);
                }
            }
        }
    }
}
