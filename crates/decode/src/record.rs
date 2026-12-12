//! **What a protocol's decoder writes** ([`Records`]): the legs of its
//! swaps ([`Leg`]), its launches ([`Launch`]), its liquidity
//! ([`Liquidity`]), and the wallets its accounts trade for ([`Agent`]).
//!
//! Records are plain data with no lifetime: addresses by value, calls by
//! position, amounts in atoms, and text by a range of bytes the
//! transaction holds ([`Span`]). So a [`crate::Scratch`] keeps them from
//! one transaction to the next, and a warm one allocates nothing.

use solana_address::Address;

use crate::tx::CallAt;

/// **One side of a swap**: what left the trader, or what reached them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Side {
    /// The mint. SOL, wrapped or as lamports, is the native mint
    /// ([`crate::walk::NATIVE_MINT`]): the default quote, and the joining
    /// of a route's legs and of a split's branches, read it as one.
    pub mint: Address,
    pub atoms: u64,
    /// `None` where the transaction does not say: never guessed.
    pub decimals: Option<u8>,
    /// The account the atoms left or reached, where the call names it.
    pub account: Option<Address>,
}

/// What a fee is, as the venue's program names its share.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FeeKind {
    /// Kept by the pool, for its liquidity.
    Lp,
    Protocol,
    /// The creator's of the coin or the pool.
    Creator,
    /// A platform's that launched through the venue.
    Platform,
    Referral,
    Other,
}

/// **A fee a swap paid**, in atoms of its mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fee {
    pub kind: FeeKind,
    pub mint: Address,
    pub atoms: u64,
    pub recipient: Option<Address>,
}

/// **The fees of one swap**: up to [`FeeList::CAP`], kept in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FeeList {
    fees: [Option<Fee>; FeeList::CAP],
}

impl FeeList {
    /// The most fees a leg says.
    pub const CAP: usize = 4;

    pub const fn new() -> FeeList {
        FeeList {
            fees: [None; FeeList::CAP],
        }
    }

    /// Adds `fee`, or hands it back where the list is full.
    pub fn push(&mut self, fee: Fee) -> Result<(), Fee> {
        match self.fees.iter_mut().find(|f| f.is_none()) {
            Some(free) => {
                *free = Some(fee);
                Ok(())
            }
            None => Err(fee),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Fee> {
        self.fees.iter().map_while(Option::as_ref)
    }

    pub fn len(&self) -> usize {
        self.iter().count()
    }

    pub fn is_empty(&self) -> bool {
        self.fees[0].is_none()
    }
}

/// **One swap, as the program that made it ran it** (a venue's, or a hop
/// of an aggregator's route).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Leg {
    /// The call that made it.
    pub at: CallAt,
    /// The venue's program: for an aggregator's leg, the program of the
    /// venue its hop ran on, as the route says it, else the aggregator's
    /// own.
    pub program: Address,
    /// The pool, where the venue has one and the call names it.
    pub pool: Option<Address>,
    /// The mint the pool or curve prices, where the venue says which of
    /// its two it is: a swap between two mints neither of which is a
    /// quote of the build buys it where it reaches the trader, and sells
    /// it where it leaves.
    pub base: Option<Address>,
    /// The wallet the swap was for.
    pub trader: Address,
    pub input: Side,
    pub output: Side,
    pub fees: FeeList,
    /// The pool's reserves after the swap, of the input's mint and of the
    /// output's, where the program says them.
    pub reserves_after: Option<[u64; 2]>,
}

/// **A range of bytes the transaction holds**: of a call's data, or of
/// a `Program data:` payload the call logged ([`crate::Payload`]).
/// [`crate::Decoded::bytes`] and [`crate::Decoded::text`] read it back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Span {
    Data { call: CallAt, start: u32, end: u32 },
    Log { payload: u32, start: u32, end: u32 },
}

/// **A launch curve's reserves**, in atoms: what it prices on, and
/// where the program says it, what it holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub virtual_base: u64,
    pub virtual_quote: u64,
    pub real_base: Option<u64>,
    pub real_quote: Option<u64>,
}

/// **A coin created on a launch curve.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Create {
    pub at: CallAt,
    pub program: Address,
    pub mint: Address,
    pub curve: Option<Address>,
    pub creator: Option<Address>,
    /// The mint the curve is priced in.
    pub quote: Option<Address>,
    pub name: Option<Span>,
    pub symbol: Option<Span>,
    pub uri: Option<Span>,
    pub decimals: Option<u8>,
    pub supply: Option<u64>,
    /// The curve as it opens.
    pub reserves: Option<Reserves>,
}

/// **A trade on a launch curve**, beside its [`Leg`]: the curve after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurveTrade {
    pub at: CallAt,
    pub program: Address,
    pub mint: Address,
    pub curve: Option<Address>,
    pub reserves: Option<Reserves>,
}

/// **A curve that has sold what it sells.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Complete {
    pub at: CallAt,
    pub program: Address,
    pub mint: Address,
    pub curve: Option<Address>,
    /// The mint the curve was priced in, where the program says it.
    pub quote: Option<Address>,
}

/// **A complete curve moved into a pool.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Migrate {
    pub at: CallAt,
    pub program: Address,
    pub mint: Address,
    pub curve: Option<Address>,
    /// The mint the curve was priced in, the pool's other mint, where the
    /// program says it.
    pub quote: Option<Address>,
    /// The program of the pool it moved into, and the pool.
    pub to: Option<Address>,
    pub pool: Option<Address>,
    pub base_atoms: Option<u64>,
    pub quote_atoms: Option<u64>,
}

/// **What a launchpad's call did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    Create(Create),
    Trade(CurveTrade),
    Complete(Complete),
    Migrate(Migrate),
}

/// What a liquidity call did to a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Change {
    Open,
    Add,
    Remove,
}

/// **Liquidity put into a pool or taken out**, by its owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Liquidity {
    pub at: CallAt,
    pub program: Address,
    pub change: Change,
    pub pool: Address,
    pub owner: Address,
    /// The pool's two mints, and what of each moved.
    pub sides: [Option<Side>; 2],
    /// The pool's shares minted or burnt.
    pub lp: Option<Side>,
}

/// **An account that trades for a wallet**, as a protocol's instruction
/// names the two: a limit order's escrow authority for the order's owner,
/// a position's account for whoever holds the position. A leg whose
/// trader is `agent`, of the call `at` or of a call made under it, is
/// `owner`'s trade; a leg of any other call is not, though its trader be
/// the same account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Agent {
    /// The call that names them.
    pub at: CallAt,
    pub agent: Address,
    pub owner: Address,
}

/// **Where a decoder writes**: lists kept from one transaction to the
/// next, cleared and never shrunk.
///
/// A decoder adds to them and reads them; it cannot clear what the calls
/// before its own wrote, nor what it wrote before a call it then fails
/// ([`crate::Decoders::decode`] takes that back):
///
/// ```compile_fail
/// fn erase(out: &mut dad_decode::Records) {
///     out.clear();
/// }
/// ```
#[derive(Debug, Default)]
pub struct Records {
    legs: Vec<Leg>,
    launches: Vec<Launch>,
    liquidity: Vec<Liquidity>,
    agents: Vec<Agent>,
}

/// How long each list of [`Records`] was: what a call that gives nothing
/// is put back to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Mark(usize, usize, usize, usize);

impl Records {
    pub fn leg(&mut self, leg: Leg) {
        self.legs.push(leg);
    }

    pub fn launch(&mut self, launch: Launch) {
        self.launches.push(launch);
    }

    pub fn liquidity(&mut self, liquidity: Liquidity) {
        self.liquidity.push(liquidity);
    }

    pub fn agent(&mut self, agent: Agent) {
        self.agents.push(agent);
    }

    pub fn legs(&self) -> &[Leg] {
        &self.legs
    }

    pub fn launches(&self) -> &[Launch] {
        &self.launches
    }

    pub fn liquidities(&self) -> &[Liquidity] {
        &self.liquidity
    }

    pub fn agents(&self) -> &[Agent] {
        &self.agents
    }

    pub fn is_empty(&self) -> bool {
        self.legs.is_empty()
            && self.launches.is_empty()
            && self.liquidity.is_empty()
            && self.agents.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.legs.clear();
        self.launches.clear();
        self.liquidity.clear();
        self.agents.clear();
    }

    pub(crate) fn mark(&self) -> Mark {
        Mark(
            self.legs.len(),
            self.launches.len(),
            self.liquidity.len(),
            self.agents.len(),
        )
    }

    /// Drops what was written after `mark`.
    pub(crate) fn back_to(&mut self, mark: Mark) {
        self.legs.truncate(mark.0);
        self.launches.truncate(mark.1);
        self.liquidity.truncate(mark.2);
        self.agents.truncate(mark.3);
    }
}
