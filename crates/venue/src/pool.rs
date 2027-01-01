//! **A pool, opened**: one market of a venue, decoded from its account,
//! ready to be quoted and built on.
//!
//! A caller opens a pool when its account is written
//! ([`Venue::open`](crate::Venue::open)) and keeps the result until the next
//! write. What the pool holds is what its own account says; everything else
//! a quote or a leg reads (vault balances, configs, arrays, mints) comes
//! through [`Accounts`] at the time of the call, so one opened pool serves
//! any number of quotes on moving state.

use std::num::NonZeroU64;
use std::sync::Arc;

use solana_address::Address;

use crate::account::{Accounts, Clock};
use crate::info::Info;
use crate::leg::{Decline, Leg, LegReq};
use crate::quote::{Mode, Query, Quoted, Refusal, Walk};

/// One of a pool's two mints, and how the pool holds it for a trader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Side {
    pub mint: Address,
    /// The token program the mint lives under.
    pub token_program: Address,
    /// `true` where this side is native SOL: the venue takes it from and
    /// pays it to the trader's own lamports, not a wrapped-SOL token
    /// account. `mint` is then the wrapped-SOL mint, the name SOL has in a
    /// route.
    pub native: bool,
}

/// Which way a swap crosses a pool, in the pool's own terms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    /// The quote goes in, the base comes out.
    Buy,
    /// The base goes in, the quote comes out.
    Sell,
}

/// A pool's two sides. `base` is what the pool is a market OF, `quote` what
/// it is priced in, as the venue itself orders them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pair {
    pub base: Side,
    pub quote: Side,
}

impl Pair {
    pub fn has(&self, mint: &Address) -> bool {
        self.base.mint == *mint || self.quote.mint == *mint
    }

    /// The side `mint` is traded against, if `mint` is one of the two.
    pub fn other(&self, mint: &Address) -> Option<Side> {
        if self.base.mint == *mint {
            Some(self.quote)
        } else if self.quote.mint == *mint {
            Some(self.base)
        } else {
            None
        }
    }

    /// The side of `mint`, if it is one of the two.
    pub fn side(&self, mint: &Address) -> Option<Side> {
        if self.base.mint == *mint {
            Some(self.base)
        } else if self.quote.mint == *mint {
            Some(self.quote)
        } else {
            None
        }
    }

    /// The way a swap that gives `input` crosses the pool, if `input` is
    /// one of the two.
    pub fn direction(&self, input: &Address) -> Option<Direction> {
        if self.quote.mint == *input {
            Some(Direction::Buy)
        } else if self.base.mint == *input {
            Some(Direction::Sell)
        } else {
            None
        }
    }
}

/// A quote and the pool as that swap leaves it ([`Pool::quote_after`]).
pub type After = Result<(Quoted, Arc<dyn Pool>), Refusal>;

/// A pool, opened.
///
/// Every method is a pure function of its arguments and of what the pool
/// was opened from: no I/O, no clock, no lock, no global. A pool may
/// remember what it computed for itself (an address it derived): that never
/// changes an answer, and no call waits on another.
/// **A reserve term the swap program reads at execution** (a `JIT`
/// candidate, SPEC §4.6.1): `±u64_le(account[off..off+8])`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JitRead {
    pub account: Address,
    pub neg: bool,
    pub off: u16,
    /// The eight bytes are an `i64` (kernel 2 only).
    pub signed: bool,
}

/// **How the swap program re-prices a pool when it runs**: its two fees in
/// parts per million, and either where each reserve of a constant product
/// is (kernel 1, [`dad_wire::jit::quote`]: up to four terms a side), or a
/// concentrated pool's price, liquidity and range (kernel 3, `cl`). Every
/// account is among those the pool's leg names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JitReads {
    pub fee_in_ppm: u32,
    pub fee_out_ppm: u32,
    pub input: Vec<JitRead>,
    pub output: Vec<JitRead>,
    pub cl: Option<JitCl>,
    pub curve: Option<JitCurve>,
    /// Kernel 4: a pair of liquidity bins.
    pub bins: Option<JitBins>,
}

/// **A pair of liquidity bins as kernel 4 reads it** ([`dad_num::bins::exact_in`]):
/// its active bin (its bin step the two bytes four on) and its fee block,
/// both in the pair's account, the bin arrays the leg names, which way,
/// where the fee is taken, whether its bins' orders sell, and the most
/// bins a quote walks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JitBins {
    pub active: JitRead,
    pub fees: JitRead,
    pub arrays: Vec<Address>,
    pub swap_for_y: bool,
    pub fee_on_input: bool,
    pub orders: bool,
    pub most_bins: u8,
}

/// **A curve as kernel 2 reads it** ([`dad_wire::jit::curve_quote`]): its
/// fee (`mode` one of `dad_wire::jit::CURVE_*`, three shares in basis
/// points or one rate in millionths), and up to two terms each for the
/// input reserve, the most the venue takes, the output reserve and the
/// most its product pays (an empty cap is none). The two fees of
/// [`JitReads`] are not read with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JitCurve {
    pub mode: u8,
    pub rates: [u16; 3],
    pub rate_ppm: u32,
    pub input: Vec<JitRead>,
    pub in_cap: Vec<JitRead>,
    pub output: Vec<JitRead>,
    pub out_cap: Vec<JitRead>,
}

/// **A concentrated pool as kernel 3 reads it**
/// ([`dad_num::cl::in_range_exact_in`]): where its `√P` and its `L` are (each a
/// `u128` LE), which way the swap goes, and the range the quote holds it
/// to: the program prices it only while `√P` is in `[lower, upper]` and the
/// whole share stays there, where no tick is crossed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JitCl {
    pub sqrt_price: JitRead,
    pub liquidity: JitRead,
    pub a_to_b: bool,
    pub lower: u128,
    pub upper: u128,
    /// The position form (an AMM of positions, [`dad_num::cl::position_exact_in`]):
    /// where the pool tracks the output, its fee then a numerator over 10⁹
    /// in [`JitReads`]' fee words (the input's or the output's).
    pub tracked_out: Option<JitRead>,
    /// The walk form ([`dad_num::cl::walk_exact_in`]): the ticks the
    /// walk may cross, in order, each its net liquidity's read and the
    /// range of the turn after it; `upper` or `lower` toward the move is
    /// then the first of them.
    pub crossings: Vec<JitCross>,
}

/// **A tick a kernel 3 walk crosses**: where its net liquidity is (an
/// `i128` at `net.off` of `net.account`), and the turn after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JitCross {
    pub net: JitRead,
    pub lower: u128,
    pub upper: u128,
}

/// **A concentrated pool's walk across its next ticks, held to its module's
/// quote**: `ticks` are the initialized ticks the swap meets in its
/// direction, in order, each its √P, its net liquidity now and where that
/// is read; the first turn runs from `turn`'s price to the first, the
/// others from one to the next, the last up to the one after the ticks
/// crossed. Each amount up to the most the walk serves, at sixteen points
/// and the edges of its turns, must be quoted by the module as the walk
/// quotes it; else `None`, and the caller keeps its one turn.
pub fn cl_walk(
    pool: &dyn Pool,
    input: &Address,
    (accounts, clock): (&dyn Accounts, &Clock),
    turn: dad_num::cl::Turn,
    opposite: u128,
    ticks: &[(u128, i128, JitRead)],
) -> Option<(u128, u128, Vec<JitCross>)> {
    let a_to_b = turn.a_to_b;
    if ticks.len() < 2 || turn.fee_out != 0 {
        return None;
    }
    let crossed = ticks.len().min(dad_wire::consts::JIT_WALK_TICKS + 1) - 1;
    let bound = |k: usize| ticks[k].0;
    let range = |far: u128, near: u128| if a_to_b { (far, near) } else { (near, far) };
    let (lower, upper) = range(bound(0), opposite);
    let crosses: Vec<dad_num::cl::Cross> = (0..crossed)
        .map(|k| {
            let (lower, upper) = range(bound(k + 1), bound(k));
            dad_num::cl::Cross {
                net: ticks[k].1,
                lower,
                upper,
            }
        })
        .collect();
    let first = dad_num::cl::Turn {
        lower,
        upper,
        ..turn
    };
    let walk = |amount: u64| dad_num::cl::walk_exact_in(&first, &crosses, amount);
    let module = |amount: u64| {
        pool.quote(&Query {
            accounts,
            clock,
            input: *input,
            amount,
            mode: crate::Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .ok()
        .map(|q| q.amount)
    };
    // The most the walk serves.
    let (mut ok, mut over) = (1u64, 2u64);
    walk(ok)?;
    while walk(over).is_some() {
        ok = over;
        over = over.checked_mul(2)?;
    }
    while over - ok > 1 {
        let mid = ok + (over - ok) / 2;
        if walk(mid).is_some() {
            ok = mid;
        } else {
            over = mid;
        }
    }
    let most = ok;
    let points = (1..=16u64).map(|k| most / 16 * k).chain([most]);
    for amount in points.filter(|&a| a > 0) {
        if walk(amount)? != module(amount)? {
            return None;
        }
    }
    let crossings = (0..crossed)
        .map(|k| JitCross {
            net: ticks[k].2,
            lower: crosses[k].lower,
            upper: crosses[k].upper,
        })
        .collect();
    Some((lower, upper, crossings))
}

/// **The range a concentrated pool's quote holds a `JIT` candidate to**,
/// for its `turn` now (the turn's own range not read): toward where the
/// swap moves the price, the edge is where the largest amount the module
/// quotes in one turn of its walk (`walk_steps` 1), and at kernel 3's own
/// price, takes `√P`; the other side is `opposite`, which the module gives
/// (the next tick a price moving the other way could have liquidity at).
/// `None` where not even one atom is quoted so.
pub fn cl_range(
    pool: &dyn Pool,
    input: &Address,
    (accounts, clock): (&dyn Accounts, &Clock),
    turn: dad_num::cl::Turn,
    opposite: u128,
) -> Option<(u128, u128)> {
    let a_to_b = turn.a_to_b;
    let unset = dad_num::cl::Turn {
        lower: if a_to_b { 0 } else { opposite },
        upper: if a_to_b { opposite } else { u128::MAX },
        ..turn
    };
    let one_turn = |amount: u64| -> bool {
        let q = pool.quote(&Query {
            accounts,
            clock,
            input: *input,
            amount,
            mode: crate::Mode::ExactIn,
            walk: Walk::WIDEST,
        });
        match q {
            Ok(q) => {
                q.walk_steps == Some(1)
                    && dad_num::cl::in_range_exact_in(&unset, amount) == Some(q.amount)
            }
            Err(_) => false,
        }
    };
    // The least amount quoted in one turn: one atom may net nothing.
    let mut ok = 1u64;
    while !one_turn(ok) {
        if ok >= 1 << 40 {
            return None;
        }
        ok *= 2;
    }
    let mut over = ok * 2;
    while one_turn(over) {
        ok = over;
        if over > u64::MAX / 2 {
            break;
        }
        over *= 2;
    }
    while over - ok > 1 {
        let mid = ok + (over - ok) / 2;
        if one_turn(mid) {
            ok = mid;
        } else {
            over = mid;
        }
    }
    let available = u64::try_from(
        u128::from(ok) * (dad_num::cl::FEE_DEN - u128::from(turn.fee_in)) / dad_num::cl::FEE_DEN,
    )
    .ok()?;
    let edge =
        dad_num::cl::next_sqrt_price(turn.sqrt_price, turn.liquidity, available, true, a_to_b)?;
    Some(if a_to_b {
        (edge, opposite)
    } else {
        (opposite, edge)
    })
}

/// **The call that ran a swap, as its program saw it**: what a program
/// that prices its caller ([`Pool::prices_caller`]) reads past the state
/// of its accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Called<'a> {
    /// The data of `Sysvar1nstructions…` as the swap read it: the
    /// transaction's top-level instructions, each account flagged signer
    /// and writable, and the place of the one running.
    pub instructions: &'a [u8],
    /// The swap's own data.
    pub data: &'a [u8],
    /// The swap's accounts in its order, each with whether the transaction
    /// signed it. An address a program signs for in a call it makes is
    /// not marked: the transaction does not say it, and the pool's module
    /// knows which program signs for which of its addresses.
    pub accounts: &'a [(Address, bool)],
    /// How deep in calls the swap ran, 1 at the top level, where the
    /// source says.
    pub height: Option<u8>,
    /// The program that called the swap: `None` at the top level, or where
    /// the source does not say how deep it ran.
    pub caller: Option<Address>,
}

/// **What a leg may leave of its input in its source**
/// ([`Pool::keeps_input`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kept {
    /// Nothing: the leg takes its input whole.
    #[default]
    Nothing,
    /// Less than what one atom of the output costs, or an atom its fees
    /// round away: the program takes back what buys no other atom. A route closes a wrapped SOL account in the
    /// middle over it, which gives it back as SOL; it takes any other such
    /// account only where the wallet has it already, since one it made
    /// would stay open, its rent worth more than what the route gains.
    Dust,
    /// What is under a lot, or under the price of one. An account in the
    /// middle of a route is then left open.
    Lots,
}

/// **How far a pool that stopped is in its move to another** (a launch
/// curve's migration), as its own accounts say ([`Pool::moved`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Moved {
    /// They do not say, or the pool does not move: the default.
    #[default]
    Unsaid,
    /// It has not moved: what it raised is still in it, and no pool of its
    /// pair is the one it moves to, whoever opened it and wherever it is.
    Waits,
    /// It moved: the pool it moved to is on chain.
    Landed {
        /// What it raised, in atoms of its pair's quote: what the other pool
        /// was opened with, less the migration's fees.
        raised: u64,
    },
}

pub trait Pool: Send + Sync {
    /// The venue the pool is a market of: its module's own [`Info`].
    fn info(&self) -> &'static Info;

    /// The pool's address.
    fn key(&self) -> Address;

    fn pair(&self) -> Pair;

    /// **Whether a trade of `input` here takes lamports out of an account
    /// the System program owns** (a curve's SOL vault, say). The `swap`
    /// program holds every writable System account of a route never to go
    /// down (`program/SPEC.md` §6), so such a step is sent alone, as the
    /// venue's own instruction, and joins no route of several steps.
    fn debits_a_system_account(&self, input: &Address) -> bool {
        let _ = input;
        false
    }

    /// **How far it is in its move to another pool**, where it is one that
    /// moves. [`Moved::Unsaid`], the default.
    fn moved(&self) -> Moved {
        Moved::Unsaid
    }

    /// **The pool it moves to, as its own accounts name it**, whether it
    /// moved or not: the program it is of and its address. What the coin
    /// alone does not derive ([`Venue::successors`](crate::Venue::successors)
    /// gives what it does): a config its platform names. `None`, the
    /// default.
    fn successor(&self) -> Option<(Address, Address)> {
        None
    }

    /// **What it holds of its pair**, in atoms, the base's first, where no
    /// account of its own says it: a pool of shares of a vault, whose token
    /// account is every pool's of its mint. `None`, the default: what the
    /// vaults its account names hold ([`Named::vaults`](crate::Named)).
    fn reserves(&self, accounts: &dyn Accounts, clock: &Clock) -> Option<[u64; 2]> {
        let _ = (accounts, clock);
        None
    }

    /// Whether this pool's own instruction, for a trade of `input` in the
    /// leg's `mode`, needs the `swap` program to enforce the trader's
    /// minimum output. Such a trade cannot be sent alone, even if the venue
    /// has no row in the deploy's config.
    ///
    /// `false`, the default, is a promise: sent alone, the instruction pays
    /// the request's minimum ([`LegReq::min_out`]) or fails, wherever the
    /// pool stands when it lands. It carries the minimum and the program
    /// holds it, or the program pays at a rate that nothing moves and the
    /// leg is declined for more. A limit on something else (the pool's
    /// price, a share of it) is no minimum: the pool can move so that it
    /// passes and the trader is paid less. Nor is a minimum the program
    /// scales down, or an output pinned that it pays in part, where the
    /// trade comes to take all the pool has left.
    fn requires_swap_program(&self, input: &Address, mode: Mode) -> bool {
        let _ = (input, mode);
        false
    }

    /// **What a leg asked `q` may leave of its input in its source**
    /// ([`Kept`]), once it lands: said of the pool as it stands and as a
    /// trade before this one may leave it, not of the one amount at the one
    /// state, which a leg that lands a slot later does not find. A route of
    /// the `swap` program then holds its source to spend at most the input,
    /// not all of it, and the trader to the route's floor, as an exact-out
    /// route is. [`Kept::Nothing`], the default: the leg takes its input
    /// whole, wherever the pool stands.
    ///
    /// An atom that one amount in thousands leaves (fees rounded each on its
    /// own) is said of the amount asked alone. Where another amount reaches
    /// the leg, one time in those thousands the route fails whole; said of
    /// every amount, it would take from a wallet with no account of the mint
    /// every route that passes through it.
    fn keeps_input(&self, _q: &Query<'_>) -> Kept {
        Kept::Nothing
    }

    /// **Whether the venue's program calls the token program's
    /// `SyncNative` on the account it pays wrapped SOL into.** That call
    /// also writes the rent reserve the account records again, at what the
    /// chain asks today, and an account made when rent cost more holds
    /// another. The `swap` program takes the reserve for a part of what the
    /// account is, and refuses a leg that changes it: a route through this
    /// pool first syncs the account, where it may be there already.
    /// `false`, the default.
    fn syncs_output(&self, _output: &Address) -> bool {
        false
    }

    /// The atoms in one input lot where the venue's patchable amount is
    /// expressed in lots. `None` means the amount is already in atoms.
    fn amount_in_divisor(&self, _input: &Address) -> Option<NonZeroU64> {
        None
    }

    /// **Whether the module prices a
    /// [`Mode::ExactOut`] query of `input` on this
    /// pool.** Where it is `false` such a query is
    /// [`Refusal::Unsupported`], and the caller searches for the input on
    /// exact-in quotes. Where it is `true` the mode is never why a query
    /// has no number: a swap an exact-in query prices is not refused as
    /// `unsupported` when it is asked the other way. What refuses a swap
    /// both ways (an account not held, a pool that does not trade, a mint
    /// the module does not price) refuses it here too.
    ///
    /// By default what the venue's descriptor says of every pool
    /// ([`Info::quotes_exact_out`]). A pool narrows it where its own kind
    /// is one the module does not invert (a pool that takes its fee from
    /// the output, say): the instruction that pins the output exists there
    /// all the same ([`Info::pins`]). A pool never widens it: where the
    /// descriptor says no, the answer is no.
    fn quotes_exact_out(&self, input: &Address) -> bool {
        self.info().quotes_exact_out(&self.pair(), input)
    }

    /// **The accounts a quote and a leg read besides the pool**, when
    /// `input` is the mint that goes in: what the caller must hold for
    /// [`Pool::quote`] to answer something else than [`Refusal::NotHeld`]
    /// and [`Pool::leg`] something else than [`Decline::NotHeld`]. On a pool
    /// that walks, the arrays depend on the price and on what the caller
    /// holds of the accounts that index them: the list is good until the
    /// pool or an account of the list is written, or the caller comes to
    /// hold one of them it did not.
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address>;

    /// **The trader's own accounts a leg reads**, besides its token
    /// accounts: what a venue keeps of each trader (a volume account), at
    /// the addresses `trader` derives. A caller that builds for a wallet
    /// reads them with the wallet's accounts, so that a leg knows whether
    /// each is there rather than budgeting for one it does not hold. None
    /// by default.
    fn trader_reads(&self, _trader: &Address) -> Vec<Address> {
        Vec::new()
    }

    /// **The trader's own accounts a leg must know** to say whether the
    /// venue serves the wallet: an account whose being there, or whose
    /// bytes, is what refuses it. None by default.
    ///
    /// An account there and one read not on chain are both known, and the
    /// module judges them: a leg, or [`Decline::Trader`]. One not held is
    /// neither, and its leg is [`Decline::NotHeld`]: never a leg, and
    /// never [`Decline::Trader`]. A caller that builds for a wallet reads
    /// each of them for that build, whatever it was told of the wallet,
    /// and builds no leg of the pool where one was not read.
    ///
    /// A pool that names any answers [`Pool::leg_shape`] too: a search
    /// measures its routes before there is a wallet to judge.
    fn trader_needs(&self, _trader: &Address) -> Vec<Address> {
        Vec::new()
    }

    /// **Whether `key`, one of [`Pool::reads`], is an account many pools
    /// read whose writes by the others leave this pool's price where it
    /// was**: a vault a program keeps for every pool of a mint, the
    /// vault's token account, its share mint, which another pool's swap
    /// moves in step with what each pool's shares are worth; a token
    /// account every pool pays its fees into ([`Pool::paid`]); a switch of
    /// the program, of which a quote asks only whether swaps run. A caller that
    /// follows pools write by write reads such an account as it is now at
    /// each quote, rather than opening every pool that reads it again at
    /// each write of it: what the pool's spot answer was worked out on may
    /// then lag it by what another pool's write moved of this pool's share
    /// (a unit's rounding, the vault's yield), and its quotes do not. One
    /// the pool's own swaps write is written with an account of its own,
    /// which opens it again. `false`, the default: every write of an
    /// account the pool reads may move its price.
    fn shared(&self, _key: &Address) -> bool {
        false
    }

    /// **Whether `key`, one the pool says is [`Pool::shared`], is a token
    /// account its swaps only pay into**: a quote and a leg ask whether it
    /// is there and takes tokens, never what it holds. A caller that
    /// follows pools then takes a write that changes its balance alone for
    /// no change: other pools pay into it all the time, and nothing worked
    /// out on it is out of date. `false`, the default.
    fn paid(&self, _key: &Address) -> bool {
        false
    }

    /// What a swap pays. See [`crate::quote`].
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal>;

    /// **Whether the pool's program prices the transaction that calls
    /// it**: it reads the transaction's top-level instructions (the
    /// instructions sysvar) and pays by them, as a venue that charges some
    /// callers more than others. Its quote then stands for the router's own
    /// transaction, and a fill in another's is measured by
    /// [`Pool::quote_called`]. `false`, the default: no transaction moves
    /// what a swap pays.
    fn prices_caller(&self) -> bool {
        false
    }

    /// **What a swap pays in the call `called`**: the transaction's
    /// instructions sysvar as the swap read it, and the swap's own call
    /// ([`Called`]). Where [`Pool::prices_caller`], the program's answer
    /// to that call; by default [`Pool::quote`].
    fn quote_called(&self, q: &Query<'_>, _called: &Called<'_>) -> Result<Quoted, Refusal> {
        self.quote(q)
    }

    /// **What an amount is worth at the pool's price before a swap moves
    /// it.** See [`crate::spot`].
    ///
    /// The query is a quote's, and the answer an amount:
    ///
    /// - [`Mode::ExactIn`]: what `amount` of the
    ///   input would pay at the spot rate, rounded up;
    /// - [`Mode::ExactOut`]: what `amount` of the
    ///   output would cost at the spot rate, rounded down. Answered on
    ///   every side, whether or not the venue pins its output there: the
    ///   mode is never why there is no number. It can be zero.
    ///
    /// The rate is what an exact-in quote of `input` pays for an atom as
    /// its amount goes to nothing, on the state held, the venue's fees
    /// taken: on a pool that walks, the price at which the next atom
    /// trades that way. It is taken whole from that state and applied
    /// once: the answer is the exact rounding of `amount` times it, and
    /// [`u64::MAX`] past a u64, which is that much at least and not a
    /// number.
    ///
    /// **It is never less than a swap of `amount` would be paid if it did
    /// not move the price**: the reference a swap is measured against.
    /// [`Pool::quote`] of the same amount pays no more (exact-in) and
    /// takes no less (exact-out). So a fee that can only grow with the
    /// size of a swap is taken at no size, and a fee that can fall with
    /// size at the amount: what a mint withholds on a transfer is the
    /// mint's own fee for the amount each side really moves, and the
    /// answer is one rate between the amounts the pool itself moves. A
    /// module that cannot do that for a fee says so on its page, with the
    /// exact bound of what a swap can be paid over the answer; where it is
    /// its program's rounding of a fee, the pool declares it
    /// ([`Pool::small_trade_bound`]).
    ///
    /// Refused as a quote is for what the pool's state and the mint say:
    /// an amount of zero ([`Refusal::Degenerate`], before anything else
    /// is looked at), a mint that is not the pool's, an account not held
    /// or absent (one a quote of that direction reads too, with its
    /// address), a pool that does not trade, a kind of pool or a mint the
    /// module does not price. Never for the amount: a pool that cannot
    /// fill `amount` still has a spot rate, and [`Refusal::NoDepth`] is
    /// for a pool with nothing to trade that way at any amount.
    ///
    /// It reads no account a quote of the same direction does not read,
    /// allocates nothing, and derives no address a quote of the pool does
    /// not derive.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal>;

    /// **The small-trade bound: the most a swap of `q` beats the spot
    /// answer for `q`**, where the venue's program rounds a fee down and
    /// a swap keeps what the rounding leaves. See [`crate::spot`].
    ///
    /// - [`Mode::ExactIn`]: the atoms of the output
    ///   a swap of `amount` is paid over [`Pool::at_spot`] at most;
    /// - [`Mode::ExactOut`]: the atoms of the
    ///   input a swap that pins `amount` of the output takes under it at
    ///   most, where the pool quotes one ([`Pool::quotes_exact_out`]).
    ///
    /// Zero, the default, is "never worse than a swap": a module that
    /// declares nothing is held to it at every amount. A module whose
    /// program rounds a fee down answers its bound as its page states it,
    /// at the amount and on the state held: what the rounding leaves at
    /// that amount where the module can tell it without pricing the swap
    /// (a fee taken on what enters), the most it can leave where it
    /// cannot (a fee taken on what the curve gives); zero from the amount
    /// where the pool's own impact covers the rounding, where it knows
    /// that amount. It is the bound of the answer, not of a quote: no
    /// quote of the amount is read for it. A module's tests pin how near a
    /// swap comes to it, so that a looser bound fails.
    ///
    /// It reads no account [`Pool::at_spot`] does not read, allocates
    /// nothing, derives nothing, and is zero where the pool has no spot
    /// answer.
    fn small_trade_bound(&self, _q: &Query<'_>) -> u64 {
        0
    }

    /// **Reads a word of each line of memory a quote of `amount` reads
    /// first**, of the pair's base in (`base_in`) or of its quote, and
    /// answers a number of them that means nothing: a caller about to
    /// price many pools touches them all, so that their memory is fetched
    /// together and not one line after another. It moves no answer, reads
    /// no account and takes no branch on what it reads, where it can help
    /// it; it costs some loads. The default touches nothing.
    fn touch(&self, _base_in: bool, _amount: u64) -> u64 {
        0
    }

    /// [`Pool::quote`], and the pool as that swap leaves it, where the
    /// module models it: the next swap of a bundle or of a route that
    /// crosses the same pool twice is priced on the result. `None`: not
    /// modelled, and the caller does not chain swaps on this venue.
    fn quote_after(&self, _q: &Query<'_>) -> Option<After> {
        None
    }

    /// **Where the swap program reads this pool's reserves** to re-price
    /// it when it runs, for a swap that gives `input` (a `JIT` candidate).
    /// `None`, the default: the program's kernels do not price this
    /// pool's swaps to the atom, and it is never a candidate. A module
    /// that answers is held to [`dad_wire::jit::quote`] of what the reads
    /// hold paying what [`Pool::quote`] says, exact in.
    fn jit(&self, _input: &Address, _accounts: &dyn Accounts, _clock: &Clock) -> Option<JitReads> {
        None
    }

    /// The venue's own instruction for a swap. See [`crate::leg`].
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline>;

    /// **The leg a search measures**, for wallets nobody has: what
    /// [`Pool::leg`] builds for a wallet the venue serves, whoever `req`
    /// names, with nothing said of whether it serves this one. Its
    /// accounts, instructions, budget and rent are that leg's, the most
    /// one has where an account not held moves them; every decline that is
    /// not about the wallet is too.
    ///
    /// It is read for what a route costs and writes, and never sent: a
    /// caller that builds for a wallet asks [`Pool::leg`]. The default is
    /// [`Pool::leg`], right for a pool that names no
    /// [`Pool::trader_needs`]. One that does leaves out here the judgement
    /// of the wallet, and that alone: no account it names there is held,
    /// so its leg is [`Decline::NotHeld`], and with the default no route
    /// through the pool could be quoted. A pool that wraps another passes
    /// this on with [`Pool::trader_needs`].
    fn leg_shape(
        &self,
        req: &LegReq,
        accounts: &dyn Accounts,
        clock: &Clock,
    ) -> Result<Leg, Decline> {
        self.leg(req, accounts, clock)
    }

    /// **The pool again, from what its account holds now**: what
    /// [`Venue::open`](crate::Venue::open) answers on the same accounts
    /// for the candidate this pool was opened from, a pool for a pool and
    /// a refusal for a refusal. `None`, the default: the module carries
    /// nothing over, and the caller opens the pool from its venue.
    ///
    /// A caller that follows a pool write by write asks the pool it holds
    /// before it asks the venue. A module answers here where opening costs
    /// more than reading the account: what it derived for the pool (an
    /// address) holds at every state the account can have, and the pool
    /// this answers keeps it, so that following a pool derives it once.
    /// What the new state makes untrue is not kept.
    fn reopen(&self, _accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        None
    }

    /// **Works out once what the pool's quotes read of `accounts`**, which
    /// answer a moment ([`Accounts::moment`]), and keeps it with that
    /// number: what a vault holds, a config's fees, what a mint withholds,
    /// the places of an array, each with the refusal it gives where it
    /// gives one. A quote, a spot answer and a small-trade bound on
    /// accounts that answer the same number then read no account, and
    /// answer bit for bit what they answer on the accounts read one by
    /// one, refusals included; on any other accounts they read, as before.
    /// What depends on the clock or on the query is computed at the quote.
    ///
    /// It reads no account but the pool's own and those the pool reads
    /// ([`Pool::reads`]), and derives nothing a list of its reads did not
    /// derive. What it keeps depends on no supply of a mint of the pair,
    /// but where it keeps it by the accounts' supply too
    /// ([`Accounts::supply_moment`]).
    ///
    /// Asked of a pool the caller alone holds, once its reads are listed
    /// and before it is shared; a pool asked again keeps what it works out
    /// last. The default keeps nothing. [`crate::check::worked_out`] holds
    /// a pool to all of it.
    fn work_out(&mut self, _accounts: &dyn Accounts) {}

    /// **The bytes the pool keeps that grow with the accounts it reads**:
    /// what it worked out of them when it was opened or asked to
    /// ([`Pool::work_out`]), so that its quotes do not work it out again
    /// (the initialized ticks of a tick array).
    /// A caller that counts what it holds of a pool counts this with it.
    /// Zero, the default: what the pool keeps is of a size its type says.
    fn prepared_bytes(&self) -> u64 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn pair() -> Pair {
        Pair {
            base: Side {
                mint: key(1),
                token_program: key(100),
                native: false,
            },
            quote: Side {
                mint: key(2),
                token_program: key(101),
                native: true,
            },
        }
    }

    #[test]
    fn a_pair_knows_its_two_mints_and_no_other() {
        let p = pair();
        assert!(p.has(&key(1)));
        assert!(p.has(&key(2)));
        assert!(!p.has(&key(3)));
        assert_eq!(p.side(&key(1)), Some(p.base));
        assert_eq!(p.side(&key(2)), Some(p.quote));
        assert_eq!(p.side(&key(3)), None);
        assert_eq!(p.other(&key(1)), Some(p.quote));
        assert_eq!(p.other(&key(2)), Some(p.base));
        assert_eq!(p.other(&key(3)), None);
    }

    #[test]
    fn giving_the_quote_buys_and_giving_the_base_sells() {
        let p = pair();
        assert_eq!(p.direction(&key(2)), Some(Direction::Buy));
        assert_eq!(p.direction(&key(1)), Some(Direction::Sell));
        assert_eq!(p.direction(&key(3)), None);
    }
}
