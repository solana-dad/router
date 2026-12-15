//! **What a trade is held to before it is served**: what its venues keep
//! of it as fees, and what it pays against the price the pair has. Both
//! are measured on the caller's own prices, and each has a limit.
//!
//! A search ranks the routes that price, by what they pay. When the pool
//! that priced a pair stops trading, the best of what is left can be a
//! pool nobody should be sent to: one that keeps most of a trade as its
//! fee, or one a hundredth the size of the trade. Ranked by output alone
//! it is served. The trader's slippage does not help, because it is
//! measured from the quote, and the quote is that pool's own price.
//!
//! [`check`] measures a trade and answers its measures, which an answer
//! carries to the client, or what declines it:
//!
//! - **the fee** ([`trade_fee_bps`]): what the venues of the trade keep,
//!   as a share of the trade. The steps of a route compound; the routes of
//!   a split count by what each takes of the input. A module states the
//!   fee of a quote and its mint: the caller says which side of the step
//!   that is ([`FeeSide`]). What a mint itself charges on a transfer is a
//!   fee of the step that moves it: the caller adds it there, or as a
//!   step of its own where the venue charged the other side. A fee charged
//!   in a third mint is not measured here;
//! - **the impact** ([`impact_bps`]): what the trade pays for each unit,
//!   against a price of the pair. A price is two amounts, however the
//!   caller came to them ([`Reference`]), and what it is of decides what
//!   the measure can show ([`Against`]):
//!   - against **the route's own price before the trade moves it** it
//!     shows the size of the trade against its pools, and nothing else: a
//!     fee, or a price that is bad at every size, is in both and cancels.
//!     That price is what the trade's amount is worth at the spot rate of
//!     every pool it crosses, as each pool's module states it
//!     ([`Reference::own`], and below);
//!   - against **the last price of a pool of the pair that has stopped
//!     trading** it shows what the pair was worth while its market was
//!     open. A stopped pool answers no quote: the caller keeps the last
//!     state at which it priced. It is a reference from when the pool
//!     stops until another pool of the pair that can carry the trade
//!     prices; after that the pair has a market again, and may honestly
//!     trade far from where the old one closed;
//!   - against **the spot price of another route of the pair**, one that
//!     shares no pool with the trade and carries the trade's amount within
//!     the default impact limit, it shows what the pair is worth on a market the
//!     trade does not move: a fee the trade's route charges, or a price
//!     that is bad at every size, is in the trade and not in the
//!     reference;
//!   - a price the caller states by other means: what the pair last traded
//!     at, an oracle.
//!
//!   With several, the largest impact is the one held to the limit.
//!
//! A reference is not the best price any pool gives for a small amount: a
//! pool too small to carry a share of the trade prices a small amount
//! well, and every honest route would read a large impact against it.
//!
//! The limits are the request's ([`Limits`]). A request that accepts a
//! dearer pool says so and raises them; nothing is raised by default, and
//! by default a trade whose impact cannot be measured is declined. A
//! search whose best route is declined offers the next that passes and
//! says what was declined and why: the route declined can be the one that
//! pays most.
//!
//! # A trade's own price, from its modules' spot answers
//!
//! This crate knows no module: it is handed amounts. A caller that prices
//! a trade with its modules asks each pool of a route what an amount is
//! worth at the pool's price before a swap moves it, and what an amount
//! costs there (a module's spot answer, as an input and as an output),
//! and hands both chains of answers to [`Reference::own`] ([`AtSpot`]):
//!
//! - **forward, from what the route gives**: what a route takes is asked
//!   of its first pool as an input, the answer of the second, and so on.
//!   The last answer is what the route's input is worth through all of
//!   them;
//! - **backward, from what the route receives**: what a route pays is
//!   asked of its last pool as an output, the answer of the pool before,
//!   and so on. The last answer is what the route's output costs through
//!   all of them;
//! - **a pool whose module declares a small-trade bound**
//!   (`dad_venue::Pool::small_trade_bound`), where its venue's program
//!   rounds a fee down and a small swap keeps what the rounding leaves, is
//!   read with it, at what its step of the route took: forward, its answer
//!   and the bound together are what is fed to the next pool, the most a
//!   swap of the amount is paid; backward, the bound is taken off what it
//!   is asked as an output, which a swap of the step's amount is paid
//!   over the price at most. Read so, no swap is paid more than what is
//!   fed on; where the bound is nothing, the curve's slope covering the
//!   rounding, a swap that moved no price would still keep what the
//!   rounding leaves, and its loss reads low by under that (below), never
//!   under nothing. Backward, what an output costs on such a venue can
//!   be over the input that paid it by an atom, what the fee's floor
//!   leaves of that input: the backward way then reads the loss low by
//!   that atom, and never under nothing.
//!
//! Each route is read by its own price, and a split by what its routes
//! lose of all it gives:
//!
//! - **a route is read forward, and never under what it lost.** Its loss
//!   is one less what it was paid over what its amount would be paid if
//!   it moved no price. An answer is never less than that, and a worth is
//!   rounded up at every pool: the forward price is the route's true
//!   price or better, and a reading against it is the true loss or more;
//! - **backward only where the forward answer is cut, across no mint
//!   that withholds.** The backward way measures the same loss where
//!   every answer of a route is proportional to its amount, and can read
//!   less where a mint the route moves withholds a part of a transfer: a
//!   fee with a maximum is a smaller share of a larger amount, and the
//!   backward chain sends less than the trade does. A sale of 11,000,000
//!   atoms of which the mint withholds half up to 1,000,000, on a pool of
//!   9,000,000 against 9,000,000 that keeps nothing, lands 10,000,000 and
//!   is paid 4,736,842: it lost 5,263 bps of what landed. Backward its
//!   output costs 5,736,842, with the 1,000,000 the mint withholds of that
//!   much, and the sale reads 4,784 bps of the 11,000,000 it gave: the
//!   same atoms lost, of more. The mint can be any the route moves, and
//!   no share of one bounds it: a route of two pools whose middle mint
//!   withholds a tenth up to a maximum, worth more than a u64 holds
//!   through its second pool, lost 5,443 bps and reads 4,943 backward,
//!   at amounts where the mint takes its whole tenth. The backward way is
//!   there for an amount worth more than a u64 holds, where it is the
//!   only number (below), and only for a route the caller says crosses no
//!   mint that withholds anything ([`AtSpot::proportional`]). Cut across
//!   one, a route has no price, and its trade is unmeasured;
//! - **an answer cut at a u64 makes its way invalid.** A module answers
//!   the most a u64 holds for an amount worth more: that is "this much at
//!   least" and not a number, and a price built on it is under the true
//!   one. A sale of 89 times a pool that holds 1.8 · 10¹⁹ atoms of its
//!   quote is worth more than a u64 holds: measured against the most one
//!   holds it read 364 bps, and it lost 9,888. So a way with such an
//!   answer at any of its pools is not read; `u64::MAX` is taken so even
//!   where it might be exact. A trade that is priced is given no more
//!   than a u64 at every pool, and its output costs no more than that at
//!   the spot rate: the backward way is there where the forward one is
//!   cut;
//! - **a split, by what its routes lose of all it gives.** Each route's
//!   output costs, at the route's own price, so much of the input, rounded
//!   down and no more than the route takes; the trade's price is those
//!   costs added, for all its routes pay. Both are counted in parts of an
//!   atom, as many to the atom as a u64 leaves room for. Its reading is the
//!   share of all the trade gives that its routes lose, each against its
//!   own price, counted as its fee is: never under that, and over it by
//!   under a part of an atom of the input for each route. A route whose
//!   output costs nothing, or is worth nothing, lost all it took; a route
//!   paid more than its answer says loses nothing, and makes up for no
//!   other's loss. Not by the worth of the routes: what a route takes is
//!   worth what its pool prices it at, and a pool far under the pair's
//!   price makes its route's loss count for little. A pool priced a
//!   thousand times under, taking nine tenths of a trade and losing nine
//!   tenths of them, reads 81 bps by the worth and 8,100 by what the trade
//!   gives; one priced at 0.6 reads 4,265 by the worth where the same pool
//!   at the pair's price reads 5,401, a worse price turning a decline into
//!   a serve. Not by the route that loses most either: a small pool priced
//!   four times over the rest, taking a fifth of a trade and losing half of
//!   it against its own price, pays the trade a fifth more than the deep
//!   pool alone, and reads 1,006 by what the trade gives;
//! - **what rounding is left.** Each answer is off by an atom of its own
//!   mint at most, toward the trader. Forward, that atom is of the output:
//!   a trade paid `n` atoms reads `1 / (n + 1)` of itself at least, and a
//!   trade paid one atom where its amount is worth 1.6 reads a half.
//!   Rounded up to a whole atom, a worth reads a route of one pool over a
//!   half only where it is worth more than twice what it is paid, which is
//!   where it lost more than a half: at the limit a request has when it
//!   says nothing, that atom declines no route of one pool that lost a half
//!   or less. In the middle of a route it can, and in a split the routes'
//!   atoms add up: the first pool's answer of 1.05 atoms is 2, the second
//!   pool prices 2, and the route reads 5,001 bps where it lost 478;
//!   backward its output costs under an atom of the middle mint, which is
//!   nothing, and measures nothing. Such a route is read over what it lost,
//!   never under.
//!
//! **Where a trade is paid more than its answer says** the reading is
//! nothing, as for any trade that pays as well as the price or better.
//! An answer is never less than a swap of its amount would be paid if it
//! did not move the price, but for three cases where a module's answer
//! can be under that. Of the first the pool declares by how much, and a
//! caller that reads the declaration with the answer reads the loss low
//! by no more than the rounding; in the other two a trade's loss against
//! the price it really had is over what is read here by more:
//!
//! - **a venue whose program rounds a fee down**, where a small swap
//!   keeps what the rounding leaves: under an atom of the fee's mint for
//!   each part of the fee it rounds, which is worth that atom at the
//!   pool's price, and more than an atom of the output where an atom of
//!   that mint is. A fee taken before the curve leaves the swap under
//!   that many atoms of the input, worth what they are at the price; one
//!   taken after it, under that many atoms of the output. Where the pool
//!   pins an output, a fee charged on top of its cost and rounded down
//!   can leave it taking less than the answer by the fee's square of it
//!   and a few atoms. Its pool declares the most a swap of an amount is
//!   paid over the answer, and a pinned one takes under it
//!   (`dad_venue::Pool::small_trade_bound`), with the exact formula its
//!   module's page states, and nothing from the amount where the curve's
//!   own slope covers the rounding, where the module knows that amount.
//!   A caller that fed the answers alone would read a small swap as paid
//!   at the price or over it, and its loss under what it is by that
//!   bound. Fed with the bound (above), the reading is under the loss
//!   only where the bound is nothing, the curve covering the rounding: by
//!   under what the floors would leave a swap that moved no price, an
//!   atom of the input where one fee is rounded before the curve, an atom
//!   of the fee's mint for each part where several are, and never under
//!   nothing;
//!
//! - **a concentrated pool whose dynamic fee falls along the swap's
//!   walk.** The answer takes the fee of the first step, and a swap that
//!   walks toward the fee's reference inside its filter period is charged
//!   less at each group of ticks. It is never paid more than its amount
//!   is worth at the config's rate alone, so the answer is under the true
//!   price by `(10⁶ − config) / (10⁶ − first) − 1` at most, the two
//!   rates in millionths: a ninth, 11.1 %, where the first step is at the
//!   program's cap of 10 % and the config's rate next to nothing. A trade
//!   read at the limit of a half has then lost 55 % at most, and one
//!   read at nothing a tenth at most;
//! - **a Pump.fun buy that goes past its curve's last token.** The rest
//!   is bought on the pool the curve's migration opens, whose price is
//!   not the curve's: by the program's numbers a few parts in ten
//!   thousand better, and better without limit once tokens have been
//!   sent to the curve's own token account, which anyone can do and
//!   which the pool is opened with. The answer is the curve's price, the
//!   only price the coin has until that very buy. What is read is the
//!   loss against it, and there is no bound on how far that is under the
//!   loss against the two prices together. It holds all the same that a
//!   trade read under a limit was paid that share of what its spend is
//!   worth at the curve's price: nobody is paid less for what was sent
//!   to the curve's account, the buyer is paid more.
//!
//! **When no impact is measured**, and the trade is declined unless the
//! request accepts that ([`Limits::unknown_impact`]): no reference at
//! all; an own price of no route; a route with neither way a number,
//! which leaves a split with none too: a way with a pool whose module has
//! no answer, or with an answer cut, and a backward way across a mint
//! that withholds, or not said to cross none; one route read by a way
//! that measures nothing, a worth of nothing (an amount of which a mint
//! leaves nothing) or a cost of nothing (an output worth under an atom of
//! the input); a split whose routes lost all they took; or routes that
//! take or pay together past a u64.
//!
//! The split search's probe, the route's quote for a 1,024th of a trade
//! ([`crate::split::probe`]), was the reference before modules stated
//! their price. It is a price after a swap, moved by a 1,024th of what
//! the trade moves, so an impact against it reads that much under; and it
//! is a quote, so for a small trade it is a few atoms, which is all
//! rounding and hides an impact, or nothing, which measures none. The
//! probe is the split search's still, which bounds what a share of a
//! route can pay by its quote there ([`crate::split`]), and only that:
//! nothing in this module builds a reference from it.
//!
//! A share is a number of bps rounded down, and a limit is met by a share
//! equal to it. A fee never reads over what it is: it is computed to
//! eighteen digits and rounded down, so that steps whose fees together
//! are a whole number of bps can read the bps under.
//!
//! Venues round their fees up, an atom at a time, and on a trade of a few
//! thousand atoms that atom is bps of the trade: the fee held to the limit
//! is the fee less [`FEE_SLACK`] atoms a step, so that a venue charging
//! exactly the limit is not over it on a small amount. The fee answered
//! is the whole of it. A step that moves a handful of atoms is therefore
//! not held by its fee at all, which matters only for a mint of few
//! decimals, where an atom is worth something: such a trade is held by
//! its impact.

use dad_num::mul_div_floor;

/// The whole of a share, in bps.
const WHOLE: u16 = 10_000;

/// What is left of a trade after its fees is computed in parts of this:
/// eighteen digits, of which a share in bps reads the first four.
const SCALE: u128 = 1_000_000_000_000_000_000;

/// The fee over which a trade is declined, unless the request raises it: a
/// tenth of the trade.
pub const FEE_LIMIT_BPS: u16 = 1_000;

/// The impact over which a trade is declined, unless the request raises
/// it: a tenth of the reference price, as for the fee. A pool whose state
/// is off the market, or a thin one, quotes a few percent to tens of
/// percent below it; an ordinary trade pays far less than a tenth.
pub const IMPACT_LIMIT_BPS: u16 = 1_000;

/// The atoms of a step's fee that are taken for its venue's rounding when
/// the fee is held to the limit.
pub const FEE_SLACK: u64 = 4;

/// Which side of a step its venue took the fee from.
///
/// A module's quote states `fee_amount` in `fee_mint`: the side is
/// [`FeeSide::Input`] where that is the mint the step takes, and
/// [`FeeSide::Output`] where it is the mint the step pays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeeSide {
    /// From what the trader gave: the fee is part of `amount_in`.
    Input,
    /// From what the pool paid: `amount_out` is what was left.
    Output,
}

/// A step of a route as it was priced: what it takes, what it pays, and
/// what its venue charged, in atoms of the side it charged it on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub amount_in: u64,
    pub amount_out: u64,
    pub fee: u64,
    pub fee_side: FeeSide,
}

impl Step {
    /// What the step moved on the side the fee was taken from: its input,
    /// or its output before the fee.
    fn moved(&self) -> u128 {
        match self.fee_side {
            FeeSide::Input => u128::from(self.amount_in),
            FeeSide::Output => u128::from(self.amount_out) + u128::from(self.fee),
        }
    }

    /// **The fee as a share of what the step moved**, in bps rounded down,
    /// 10,000 at most: of the input, or of the output before the fee.
    /// A step that moved nothing and charged something is all fee.
    pub fn fee_bps(&self) -> u16 {
        bps_taken(kept(std::slice::from_ref(self), 0))
    }
}

/// What the steps of a route leave of what goes into it, in parts of
/// [`SCALE`] rounded up: each step leaves what it moved less its fee, of
/// what the step before left. `slack` atoms of each fee are not counted.
fn kept(steps: &[Step], slack: u64) -> u128 {
    steps.iter().fold(SCALE, |left, step| {
        let fee = u128::from(step.fee.saturating_sub(slack));
        let moved = step.moved();
        if moved == 0 {
            // Nothing moved: nothing taken, or all of it.
            return if fee == 0 { left } else { 0 };
        }
        // Under 2⁶⁰ times under 2⁶⁵: the product fits.
        (left * moved.saturating_sub(fee)).div_ceil(moved)
    })
}

/// The share taken, in bps rounded down, of a trade that keeps `kept`
/// parts of [`SCALE`].
fn bps_taken(kept: u128) -> u16 {
    ((SCALE - kept.min(SCALE)) / (SCALE / u128::from(WHOLE))) as u16
}

/// What the routes of a trade leave of it together, in parts of [`SCALE`]
/// rounded up: each route's share by what its first step takes. Where a
/// route with steps states no input there are no shares to count by, and
/// the trade is left what its dearest route leaves.
fn kept_of_all(routes: &[&[Step]], slack: u64) -> u128 {
    if let [route] = routes {
        return kept(route, slack);
    }
    let input = |route: &&[Step]| route.first().map_or(0, |step| u128::from(step.amount_in));
    let unstated = routes
        .iter()
        .any(|route| !route.is_empty() && input(route) == 0);
    if unstated {
        return routes
            .iter()
            .map(|route| kept(route, slack))
            .min()
            .unwrap_or(SCALE);
    }
    let whole: u128 = routes.iter().map(input).sum();
    if whole == 0 {
        return SCALE;
    }
    // A route at a time, each rounded up: a product is under 2¹²⁴, and
    // their sum is never formed.
    let left: u128 = routes
        .iter()
        .map(|route| (input(route) * kept(route, slack)).div_ceil(whole))
        .sum();
    left.min(SCALE)
}

/// **The fees of the steps of one route together**, in bps rounded down:
/// what is left after each step's fee is taken from what the step before
/// left. Computed from the amounts, to eighteen digits.
pub fn route_fee_bps(steps: &[Step]) -> u16 {
    bps_taken(kept(steps, 0))
}

/// **The fees of a whole trade**, in bps rounded down: one route, or the
/// routes of a split, each counted by the share of the input its first
/// step takes. A route of no steps takes nothing and charges nothing.
/// Where a route with steps states no input there are no shares: the
/// trade's fee is then its dearest route's.
pub fn trade_fee_bps(routes: &[&[Step]]) -> u16 {
    bps_taken(kept_of_all(routes, 0))
}

/// What a trade takes and pays; or a price, as two amounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Amounts {
    pub amount_in: u64,
    pub amount_out: u64,
}

/// What a reference price is the price of, and so what an impact against
/// it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Against {
    /// The trade's own route, for a small amount: the size of the trade
    /// against its pools. Fees, and a price that is bad at every size, are
    /// in both and cancel.
    Own,
    /// A pool of the pair that has stopped trading (a curve that
    /// completed, a pool that was disabled), at the last state at which it
    /// priced, which the caller kept: what the pair was worth while its
    /// market was open. A reference until another pool of the pair that
    /// can carry the trade prices.
    Stopped,
    /// Another route of the pair, one that shares no pool with the trade
    /// and carries its amount, at its spot price: what the pair is worth on
    /// a market the trade does not move. A fee the trade's route charges, or a price that is bad at
    /// every size, is in the trade and not in the reference.
    Pair,
    /// A price the caller states by other means: what the pair last traded
    /// at, an oracle.
    Stated,
}

impl Against {
    /// A fixed string, for an answer and for a count.
    pub const fn label(self) -> &'static str {
        match self {
            Against::Own => "own",
            Against::Stopped => "stopped",
            Against::Pair => "pair",
            Against::Stated => "stated",
        }
    }
}

/// A price of the pair to measure a trade against: `price.amount_out` for
/// `price.amount_in`, in the trade's own two mints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reference {
    pub against: Against,
    pub price: Amounts,
}

/// **One route of a trade at its pools' spot rates**, as their modules
/// answered, both ways. See the module's page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtSpot<'a> {
    /// What the route takes of the trade's input, and what it pays of
    /// its output.
    pub route: Amounts,
    /// **Forward**: the first pool's answer for what the route takes, as
    /// an input; the second pool's for that answer; and so on to the
    /// last, which is what the route's input is worth through it. Each
    /// with the bound its pool declares for what its step took, where it
    /// declares one (see the module's page). None where a pool had no
    /// answer.
    pub worth: &'a [u64],
    /// **Backward**: the last pool's answer for what the route pays, as
    /// an output; the answer of the pool before for that; and so on to
    /// the first, which is what the route's output costs through it. Each
    /// pool asked for its amount less the bound it declares for what its
    /// step took, where it declares one. None where a pool had no answer.
    pub cost: &'a [u64],
    /// **Whether no mint the route moves withholds anything of a
    /// transfer**, so that every answer of it is proportional to its
    /// amount. The backward chain is read, where the forward one is cut,
    /// only where this is so: a caller that does not know says no.
    pub proportional: bool,
}

impl AtSpot<'_> {
    /// The last answer of a chain, where the chain has answers and none
    /// of them is the most a u64 holds: an answer cut there is no number.
    fn last(chain: &[u64]) -> Option<u64> {
        if chain.contains(&u64::MAX) {
            return None;
        }
        chain.last().copied()
    }

    /// The route's own price: forward, and backward where the forward way
    /// is not a number and no mint of the route withholds. See the
    /// module's page.
    fn price(&self) -> Option<Amounts> {
        let forward = AtSpot::last(self.worth).map(|worth| Amounts {
            amount_in: self.route.amount_in,
            amount_out: worth,
        });
        forward.or_else(|| {
            let cost = AtSpot::last(self.cost).filter(|_| self.proportional)?;
            Some(Amounts {
                amount_in: cost,
                amount_out: self.route.amount_out,
            })
        })
    }

    /// What the route's output costs at its own price, in `parts` to an
    /// atom of the input rounded down, and no more than the route takes: a
    /// route paid as well as its price loses nothing, and makes up for no
    /// other. At a price that pays nothing, the route keeps nothing.
    fn cost(&self, parts: u64) -> Option<u64> {
        let price = self.price()?;
        let takes = u128::from(self.route.amount_in) * u128::from(parts);
        let cost = match price.amount_out {
            0 => 0,
            pays => mul_div_floor(
                u128::from(self.route.amount_out) * u128::from(parts),
                u128::from(price.amount_in),
                u128::from(pays),
            )?,
        };
        // At most what the route takes, which `parts` keeps in a u64.
        Some(cost.min(takes) as u64)
    }

    /// A split's price: what its routes' outputs cost at their own
    /// prices, added, for all they pay. Both are counted in parts of an
    /// atom, as many to the atom as leave the larger of what the routes
    /// take and pay in a u64.
    fn split(routes: &[AtSpot<'_>]) -> Option<Amounts> {
        let takes = summed(routes.iter().map(|route| Some(route.route.amount_in)))?;
        let pays = summed(routes.iter().map(|route| Some(route.route.amount_out)))?;
        let parts = u64::MAX / takes.max(pays).max(1);
        let mut costs = 0;
        for route in routes {
            // No more than `parts` times what the routes take together.
            costs += route.cost(parts)?;
        }
        Some(Amounts {
            amount_in: costs,
            amount_out: pays * parts,
        })
    }
}

/// The parts added, where each is there and the sum is under the most a
/// u64 holds: that much is a cut answer wherever it comes from.
fn summed(parts: impl Iterator<Item = Option<u64>>) -> Option<u64> {
    let mut sum = 0u64;
    for part in parts {
        sum = sum.checked_add(part?)?;
    }
    (sum != u64::MAX).then_some(sum)
}

impl Reference {
    /// **A trade's own price before it moves its pools** ([`Against::Own`]),
    /// from what its modules say its amounts are worth and cost at their
    /// spot rates. See the module's page for why a reading against it is
    /// never under what the trade lost.
    ///
    /// `routes` are the trade's routes, one or the routes of a split,
    /// each with the answers of both its chains.
    ///
    /// - **A route's price is forward**: what it takes, for what that is
    ///   worth. Where that chain has no answer, or an answer of
    ///   [`u64::MAX`], it is **backward**: what the route's output costs,
    ///   for that output, on the same terms, and only where the route is
    ///   [`AtSpot::proportional`].
    /// - **One route**: the trade's price is its route's.
    /// - **A split**: the trade's price is what every route's output costs
    ///   at that route's own price, rounded down and no more than the
    ///   route takes, added, for all the routes pay; counted in parts of an
    ///   atom, as many to the atom as a u64 leaves room for. What the
    ///   routes take and pay together is under [`u64::MAX`].
    ///
    /// Where a route has no price, or the routes together are past a u64,
    /// it is a price that takes nothing: no impact is measured against it.
    /// So is the price of a trade with no route.
    pub fn own(routes: &[AtSpot<'_>]) -> Reference {
        let price = match routes {
            [route] => route.price(),
            _ => AtSpot::split(routes),
        };
        Reference {
            against: Against::Own,
            price: price.unwrap_or(Amounts {
                amount_in: 0,
                amount_out: 0,
            }),
        }
    }
}

/// **What the trade loses against a price**, in bps rounded down: one less
/// the trade's output for a unit of input over the price's. Nothing where
/// the trade pays as well or better.
///
/// `None` where there is no price to compare: a price that takes or pays
/// nothing, or a trade that takes nothing.
pub fn impact_bps(trade: Amounts, price: Amounts) -> Option<u16> {
    if price.amount_in == 0 {
        return None;
    }
    // out/in against the price's, with no division: both products fit.
    let at_price = u128::from(price.amount_out) * u128::from(trade.amount_in);
    // A price that pays nothing, or a trade that takes nothing.
    if at_price == 0 {
        return None;
    }
    let paid = u128::from(trade.amount_out) * u128::from(price.amount_in);
    let lost = at_price.saturating_sub(paid);
    // `lost` is at most `at_price`: the share is at most the whole.
    mul_div_floor(lost, u128::from(WHOLE), at_price).map(|bps| bps as u16)
}

/// The most a trade may measure and be served. A fee or an impact limit of
/// 10,000 or more declines nothing for that measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Limits {
    /// The fees of the whole trade ([`trade_fee_bps`]).
    pub fee_bps: u16,
    /// The impact against any reference ([`impact_bps`]).
    pub impact_bps: u16,
    /// Whether a trade whose impact no reference measures is served.
    pub unknown_impact: bool,
}

impl Limits {
    /// What holds when a request says nothing.
    pub const DEFAULT: Limits = Limits {
        fee_bps: FEE_LIMIT_BPS,
        impact_bps: IMPACT_LIMIT_BPS,
        unknown_impact: false,
    };

    /// No limit: for a request that accepts any pool at any price, and for
    /// a caller that wants the measures of a trade whatever they are.
    pub const NONE: Limits = Limits {
        fee_bps: WHOLE,
        impact_bps: WHOLE,
        unknown_impact: true,
    };
}

impl Default for Limits {
    fn default() -> Limits {
        Limits::DEFAULT
    }
}

/// An impact, and what it was measured against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Impact {
    pub bps: u16,
    pub against: Against,
}

/// **The measures of a trade that is served**: an answer carries them, so
/// that a client sees what it was charged, and what it lost against what.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measured {
    /// The fees of the whole trade ([`trade_fee_bps`]).
    pub fee_bps: u16,
    /// The largest impact against a reference; `None` where no reference
    /// measured one, which the request's limits accepted.
    pub impact: Option<Impact>,
}

/// Why a trade is not served, with the measure and the limit it is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Declined {
    /// The venues of the trade keep more of it than the limit. `route` and
    /// `step` name the step that keeps the largest share of what it moved,
    /// `step_bps`.
    Fee {
        bps: u16,
        limit: u16,
        route: usize,
        step: usize,
        step_bps: u16,
    },
    /// The trade pays too little against a reference.
    Impact {
        bps: u16,
        limit: u16,
        against: Against,
    },
    /// No reference measures the trade's impact, and the request does not
    /// accept that.
    ImpactUnknown,
}

impl Declined {
    /// The labels there are, in the order [`check`] looks.
    pub const LABELS: [&'static str; 3] = ["fee_over_limit", "impact_over_limit", "impact_unknown"];

    /// A fixed string, so that declines can be counted.
    pub const fn label(&self) -> &'static str {
        match self {
            Declined::Fee { .. } => Declined::LABELS[0],
            Declined::Impact { .. } => Declined::LABELS[1],
            Declined::ImpactUnknown => Declined::LABELS[2],
        }
    }
}

/// Whether the fees exceed the limit after allowing for rounding slack.
pub(crate) fn fee_over(routes: &[&[Step]], limit: u16) -> bool {
    bps_taken(kept_of_all(routes, FEE_SLACK)) > limit
}

/// **A trade held to the limits.**
///
/// - `routes` are the trade's routes as priced, each a list of its steps
///   in order: one route, or the routes of a split;
/// - `trade` is the whole trade: what the wallet gives and receives. For a
///   trade that pins its output, what it gives is what the route spends;
/// - `references` are the prices of the pair the caller has (see the
///   module);
/// - `limits` are the request's, [`Limits::DEFAULT`] where it says
///   nothing. With [`Limits::NONE`] the answer is the trade's measures,
///   whatever they are.
///
/// The fee is looked at first: a pool that keeps most of a trade is
/// declined as that, whatever the impact reads.
pub fn check(
    routes: &[&[Step]],
    trade: Amounts,
    references: &[Reference],
    limits: Limits,
) -> Result<Measured, Declined> {
    let fee_bps = trade_fee_bps(routes);
    if fee_over(routes, limits.fee_bps) {
        let places = routes.iter().enumerate().flat_map(|(route, steps)| {
            steps
                .iter()
                .enumerate()
                .map(move |(step, priced)| (priced.fee_bps(), route, step))
        });
        // The largest share; of equal ones, the first. A trade over a fee
        // limit has a step.
        let worst = places.reduce(|worst, place| if place.0 > worst.0 { place } else { worst });
        if let Some((step_bps, route, step)) = worst {
            return Err(Declined::Fee {
                bps: fee_bps,
                limit: limits.fee_bps,
                route,
                step,
                step_bps,
            });
        }
    }
    // The largest impact; of equal ones, the first reference's.
    let impact = references
        .iter()
        .filter_map(|reference| {
            let bps = impact_bps(trade, reference.price)?;
            Some(Impact {
                bps,
                against: reference.against,
            })
        })
        .fold(None, |worst: Option<Impact>, impact| match worst {
            Some(worst) if worst.bps >= impact.bps => Some(worst),
            _ => Some(impact),
        });
    match impact {
        Some(Impact { bps, against }) if bps > limits.impact_bps => {
            return Err(Declined::Impact {
                bps,
                limit: limits.impact_bps,
                against,
            });
        }
        None if !limits.unknown_impact => return Err(Declined::ImpactUnknown),
        _ => {}
    }
    Ok(Measured { fee_bps, impact })
}

#[cfg(test)]
mod tests {
    use super::*;
    use FeeSide::{Input, Output};

    fn step(amount_in: u64, amount_out: u64, fee: u64, fee_side: FeeSide) -> Step {
        Step {
            amount_in,
            amount_out,
            fee,
            fee_side,
        }
    }

    /// The default fee limit, and half the price as the impact's: these
    /// measures read up to half, and are served.
    const HALF: Limits = Limits {
        impact_bps: 5_000,
        ..Limits::DEFAULT
    };

    fn amounts(amount_in: u64, amount_out: u64) -> Amounts {
        Amounts {
            amount_in,
            amount_out,
        }
    }

    fn against(against: Against, amount_in: u64, amount_out: u64) -> Reference {
        Reference {
            against,
            price: amounts(amount_in, amount_out),
        }
    }

    /// A step that charges `bps` of a billion atoms of input: enough of
    /// them that the atoms a venue rounds up are nothing of a bps.
    fn cheap(bps: u64) -> Step {
        step(1_000_000_000, 0, bps * 100_000, Input)
    }

    /// A sale through a pool that keeps six tenths of what it pays, and is
    /// a tenth the size of the sale: a constant product of 100,000 atoms
    /// against 1,100,000, which pays a million for a million and keeps
    /// 600,000 of it.
    const DEAR: Step = Step {
        amount_in: 1_000_000,
        amount_out: 400_000,
        fee: 600_000,
        fee_side: Output,
    };

    const SOLD: Amounts = Amounts {
        amount_in: DEAR.amount_in,
        amount_out: DEAR.amount_out,
    };

    /// The pair's price while its own pool traded: fifty for one.
    const WHILE_IT_TRADED: Reference = Reference {
        against: Against::Stopped,
        price: Amounts {
            amount_in: 1_000,
            amount_out: 50_000,
        },
    };

    /// The dear pool's own price for a thousandth of the sale, after its
    /// fee: what it pays for 976 atoms.
    fn its_own_price() -> Reference {
        let (tokens, quote) = (100_000u128, 1_100_000u128);
        let pays = |v: u64| (quote * u128::from(v) / (tokens + u128::from(v))) as u64;
        assert_eq!(pays(DEAR.amount_in), DEAR.amount_out + DEAR.fee);
        let small = DEAR.amount_in >> 10;
        against(Against::Own, small, pays(small) * 4 / 10)
    }

    /// **A pool that keeps most of a trade is declined for its fee**: six
    /// tenths of what it paid, against a limit of one.
    #[test]
    fn a_pool_that_keeps_most_of_a_trade_is_declined_for_its_fee() {
        assert_eq!(DEAR.fee_bps(), 6_000);
        assert_eq!(
            check(&[&[DEAR]], SOLD, &[WHILE_IT_TRADED], Limits::DEFAULT),
            Err(Declined::Fee {
                bps: 6_000,
                limit: 1_000,
                route: 0,
                step: 0,
                step_bps: 6_000,
            })
        );
    }

    /// **With the fee accepted, it is declined for its impact**, against
    /// each price there is: what the pair was worth while its pool traded,
    /// and the dear pool's own price for a small amount, which shows that
    /// the sale is ten times the pool. The larger is the one answered.
    #[test]
    fn with_the_fee_accepted_it_is_declined_for_its_impact() {
        let fee_accepted = Limits {
            fee_bps: 6_000,
            ..Limits::DEFAULT
        };
        let own = its_own_price();
        assert_eq!(own.price, amounts(976, 4_252));
        assert_eq!(impact_bps(SOLD, WHILE_IT_TRADED.price), Some(9_920));
        assert_eq!(impact_bps(SOLD, own.price), Some(9_081));
        let declined = |references: &[Reference]| check(&[&[DEAR]], SOLD, references, fee_accepted);
        let by = |bps, against| {
            Err(Declined::Impact {
                bps,
                limit: IMPACT_LIMIT_BPS,
                against,
            })
        };
        assert_eq!(declined(&[WHILE_IT_TRADED]), by(9_920, Against::Stopped));
        assert_eq!(declined(&[own]), by(9_081, Against::Own));
        // Another route of the pair at its spot price, sharing no pool
        // with the sale: the pair as a market the sale does not move, at
        // the price it had while its pool traded. The decline says which.
        let other_route = Reference {
            against: Against::Pair,
            ..WHILE_IT_TRADED
        };
        assert_eq!(declined(&[other_route]), by(9_920, Against::Pair));
        assert_eq!(
            declined(&[own, other_route, WHILE_IT_TRADED]),
            by(9_920, Against::Pair)
        );
        assert_eq!(
            declined(&[own, WHILE_IT_TRADED]),
            by(9_920, Against::Stopped)
        );
        assert_eq!(
            declined(&[WHILE_IT_TRADED, own]),
            by(9_920, Against::Stopped)
        );
        // A request that accepts everything is served, and told.
        assert_eq!(
            check(&[&[DEAR]], SOLD, &[own, WHILE_IT_TRADED], Limits::NONE),
            Ok(Measured {
                fee_bps: 6_000,
                impact: Some(Impact {
                    bps: 9_920,
                    against: Against::Stopped
                }),
            })
        );
    }

    /// **What a trade's own price cannot show.** A pool as deep as it
    /// needs to be, with a small fee, that prices the pair at a hundredth
    /// of what it is worth at every size: against its own price for a
    /// small amount the trade loses nothing. Against what the pair was
    /// worth while its market was open it loses ninety-nine parts of a
    /// hundred, and is declined.
    #[test]
    fn a_price_that_is_bad_at_every_size_shows_only_against_another_price() {
        let bad = step(1_000_000, 500_000, 1_450, Output);
        let trade = amounts(1_000_000, 500_000);
        let own = against(Against::Own, 1_000, 500);
        assert_eq!(
            check(&[&[bad]], trade, &[own], Limits::DEFAULT),
            Ok(Measured {
                fee_bps: 28,
                impact: Some(Impact {
                    bps: 0,
                    against: Against::Own
                }),
            })
        );
        assert_eq!(
            check(&[&[bad]], trade, &[own, WHILE_IT_TRADED], Limits::DEFAULT),
            Err(Declined::Impact {
                bps: 9_900,
                limit: IMPACT_LIMIT_BPS,
                against: Against::Stopped,
            })
        );
    }

    /// **A trade whose impact nothing measures is declined, unless the
    /// request accepts that.** A pool that pays 500 atoms for a million
    /// prices a thousandth of it at nothing: that is no price.
    #[test]
    fn an_impact_nothing_measures_is_declined_unless_accepted() {
        let thin = step(1_000_000, 500, 0, Output);
        let trade = amounts(1_000_000, 500);
        let no_price = against(Against::Own, 976, 0);
        assert_eq!(impact_bps(trade, no_price.price), None);
        for references in [&[][..], &[no_price][..]] {
            assert_eq!(
                check(&[&[thin]], trade, references, Limits::DEFAULT),
                Err(Declined::ImpactUnknown)
            );
            let accepted = Limits {
                unknown_impact: true,
                ..Limits::DEFAULT
            };
            assert_eq!(
                check(&[&[thin]], trade, references, accepted),
                Ok(Measured {
                    fee_bps: 0,
                    impact: None
                })
            );
        }
        // A reference that prices is enough, whatever the others say.
        let prices = against(Against::Stated, 2_000, 1);
        assert_eq!(
            check(&[&[thin]], trade, &[no_price, prices], Limits::DEFAULT),
            Ok(Measured {
                fee_bps: 0,
                impact: Some(Impact {
                    bps: 0,
                    against: Against::Stated
                }),
            })
        );
        // Accepting an impact nothing measures accepts no impact that is
        // measured and over the limit.
        let accepted = Limits {
            unknown_impact: true,
            ..Limits::DEFAULT
        };
        assert!(matches!(
            check(
                &[&[thin]],
                trade,
                &[against(Against::Stated, 1, 1)],
                accepted
            ),
            Err(Declined::Impact { bps: 9_995, .. })
        ));
        // The fee is held first, measured impact or not.
        assert!(matches!(
            check(&[&[DEAR]], SOLD, &[], Limits::DEFAULT),
            Err(Declined::Fee { .. })
        ));
    }

    /// What `v` of the input is worth on a constant product of `tokens`
    /// against `quote` before a swap moves it, of which the pool keeps
    /// `fee_bps` of what it pays: `v · quote / tokens`, less the fee,
    /// rounded up as a module's spot answer is.
    /// A trade of one route measured forward alone: what it takes is
    /// worth `worth` through the route.
    fn forward(trade: Amounts, worth: u64) -> Reference {
        Reference::own(&[AtSpot {
            route: trade,
            worth: &[worth],
            cost: &[],
            proportional: true,
        }])
    }

    fn at_spot(v: u64, tokens: u64, quote: u64, fee_bps: u64) -> u64 {
        let kept = u128::from(v) * u128::from(quote) * u128::from(10_000 - fee_bps);
        kept.div_ceil(u128::from(tokens) * 10_000) as u64
    }

    /// **A trade's own price is what its amount is worth at its pools'
    /// spot rates**: the dear pool's eleven of quote for a token, of which
    /// it keeps six tenths. The sale is worth 4,400,000 there and is paid
    /// 400,000: it lost ten parts of eleven to its own size, 9,090 bps.
    /// Against the pool's quote for a 1,024th of the sale it read 9,081:
    /// that quote was itself moved by a 1,024th of what the sale moves.
    #[test]
    fn a_trades_own_price_is_its_amount_at_the_spot_rate() {
        let worth = at_spot(SOLD.amount_in, 100_000, 1_100_000, 6_000);
        assert_eq!(worth, 4_400_000);
        let own = forward(SOLD, worth);
        assert_eq!(own, against(Against::Own, 1_000_000, 4_400_000));
        assert_eq!(impact_bps(SOLD, own.price), Some(9_090));
        assert_eq!(impact_bps(SOLD, its_own_price().price), Some(9_081));
        // The fee is in both and cancels: with no fee the sale is paid a
        // million where it is worth eleven, the same ten parts of eleven.
        let free = amounts(1_000_000, 1_000_000);
        let worth = at_spot(1_000_000, 100_000, 1_100_000, 0);
        assert_eq!(impact_bps(free, forward(free, worth).price), Some(9_090));
        // Held to the limit as any other reference.
        let fee_accepted = Limits {
            fee_bps: 6_000,
            ..Limits::DEFAULT
        };
        assert_eq!(
            check(&[&[DEAR]], SOLD, &[own], fee_accepted),
            Err(Declined::Impact {
                bps: 9_090,
                limit: IMPACT_LIMIT_BPS,
                against: Against::Own,
            })
        );
    }

    /// **A small trade has its own price too.** A pool of a billion tokens
    /// against 500,500 of quote pays 500 atoms for a million tokens. Its
    /// quote for a 1,024th of that is nothing, and against a price that
    /// pays nothing no impact is measured: the trade was declined. At the
    /// pool's spot rate the million are worth 500.5, which rounds up to
    /// 501: the trade lost an atom of 501, 19 bps, and is served. Every
    /// trade the pool pays an atom for has its reference, from the
    /// smallest, 1,999 tokens. A trade of a few atoms reads the atom its
    /// answer is rounded by: 3,000 tokens are worth 1.5, which is 2
    /// rounded up, and are paid 1, a half. Backward the atom it was paid
    /// costs 1,998 tokens of the 3,000, 3,340 bps, but that way is not
    /// read where the forward one is a number. A half is the limit, not
    /// over it: a worth rounded up to a whole atom reads a trade over a
    /// half only where it is worth more than twice what it is paid, which
    /// is where it lost more than a half.
    #[test]
    fn a_small_trade_is_measured_against_its_spot_answer() {
        let (tokens, quote) = (1_000_000_000u64, 500_500u64);
        let pays = |v: u64| {
            (u128::from(quote) * u128::from(v) / (u128::from(tokens) + u128::from(v))) as u64
        };
        let thin = |v: u64| step(v, pays(v), 0, Output);
        let trade = amounts(1_000_000, pays(1_000_000));
        assert_eq!(trade.amount_out, 500);
        // The probe's price: nothing for 976 tokens.
        let probe = against(Against::Own, 976, pays(976));
        assert_eq!(probe.price.amount_out, 0);
        assert_eq!(
            check(&[&[thin(1_000_000)]], trade, &[probe], Limits::DEFAULT),
            Err(Declined::ImpactUnknown)
        );
        // The spot answer: 501 for the million.
        let own = forward(trade, at_spot(1_000_000, tokens, quote, 0));
        assert_eq!(own.price.amount_out, 501);
        assert_eq!(
            check(&[&[thin(1_000_000)]], trade, &[own], Limits::DEFAULT),
            Ok(Measured {
                fee_bps: 0,
                impact: Some(Impact {
                    bps: 19,
                    against: Against::Own
                }),
            })
        );
        // From the first trade that is paid an atom, 1,999 tokens, to the
        // largest amounts: every one has its reference, and its impact.
        assert_eq!((pays(1_998), pays(1_999)), (0, 1));
        for v in [1_999u64, 2_000, 5_000, 123_456, 1 << 40, u64::MAX / 2] {
            let own = forward(amounts(v, pays(v)), at_spot(v, tokens, quote, 0));
            assert!(own.price.amount_out >= 1);
            assert!(impact_bps(amounts(v, pays(v)), own.price).is_some(), "{v}");
        }
        // A trade of a few atoms reads the atoms its venue rounds: 3,000
        // tokens are worth 1.5015, which is 2 rounded up, and are paid 1.
        let few = amounts(3_000, pays(3_000));
        assert_eq!(few.amount_out, 1);
        let own = forward(few, at_spot(3_000, tokens, quote, 0));
        assert_eq!(own.price, amounts(3_000, 2));
        assert_eq!(impact_bps(few, own.price), Some(5_000));
        // Backward the atom costs ⌊10⁹ / 500,500⌋ tokens, which reads
        // what it lost; with both chains the forward is read all the same.
        assert_eq!(impact_bps(few, amounts(1_998, 1)), Some(3_340));
        let both = Reference::own(&[AtSpot {
            route: few,
            worth: &[2],
            cost: &[1_998],
            proportional: true,
        }]);
        assert_eq!(both, own);
        assert_eq!(
            check(&[&[thin(3_000)]], few, &[both], HALF).map(|m| m.impact),
            Ok(Some(Impact {
                bps: 5_000,
                against: Against::Own
            }))
        );
        // Over a half only where worth more than twice what it is paid:
        // the atom alone declines nothing at a half, on every trade
        // from the first paid an atom to a hundred thousand tokens.
        for v in 1_999..=100_000u64 {
            let trade = amounts(v, pays(v));
            let reads = impact_bps(trade, forward(trade, at_spot(v, tokens, quote, 0)).price);
            let twice = 2 * u128::from(trade.amount_out) * u128::from(tokens);
            let within = twice >= u128::from(v) * u128::from(quote);
            assert_eq!(reads.unwrap() <= HALF.impact_bps, within, "{v}");
        }
    }

    /// **A route's price is each pool's answer fed to the next, each way,
    /// and a split's is what its routes' outputs cost at their own prices,
    /// added.** Two pools in a row, tokens to a middle mint at 3 for 1 and
    /// the middle mint to the output at 1 for 7: 1,000 tokens are worth
    /// 3,000 of the middle and those 21,000 of the output. A trade paid
    /// 18,900 through them lost a tenth. Backward its 18,900 cost 2,700 of
    /// the middle and those 900 tokens, of the 1,000 it gave: a tenth
    /// again.
    #[test]
    fn a_routes_price_is_each_pools_answer_fed_to_the_next() {
        let first = at_spot(1_000, 1_000_000, 3_000_000, 0);
        let second = at_spot(first, 5_000_000, 35_000_000, 0);
        assert_eq!((first, second), (3_000, 21_000));
        let trade = amounts(1_000, 18_900);
        let route = AtSpot {
            route: trade,
            worth: &[first, second],
            cost: &[],
            proportional: true,
        };
        let own = Reference::own(&[route]);
        assert_eq!(own, against(Against::Own, 1_000, 21_000));
        assert_eq!(impact_bps(trade, own.price), Some(1_000));
        // Backward: what the output costs at the second pool, and what
        // that costs at the first.
        let cost_of = |out: u64, tokens: u64, quote: u64| {
            (u128::from(out) * u128::from(tokens) / u128::from(quote)) as u64
        };
        let middle = cost_of(18_900, 5_000_000, 35_000_000);
        let cost = cost_of(middle, 1_000_000, 3_000_000);
        assert_eq!((middle, cost), (2_700, 900));
        let backward = Reference::own(&[AtSpot {
            worth: &[],
            cost: &[middle, cost],
            ..route
        }]);
        assert_eq!(backward, against(Against::Own, 900, 18_900));
        assert_eq!(impact_bps(trade, backward.price), Some(1_000));
        // With both, the forward price.
        let both = AtSpot {
            cost: &[middle, cost],
            ..route
        };
        assert_eq!(Reference::own(&[both]), own);
        // The routes of a split: a second route takes 500 tokens straight
        // to the output, worth 9,000 there and paid 8,100, which cost 450.
        // Each route's output costs, at its own price, 900 and 450 of the
        // 1,500 the trade gives: it lost a tenth.
        let other = AtSpot {
            route: amounts(500, 8_100),
            worth: &[9_000],
            cost: &[450],
            proportional: true,
        };
        let whole = amounts(1_500, 27_000);
        let split = Reference::own(&[both, other]);
        // In parts of an atom: as many to the atom as leave 27,000 in a
        // u64.
        let parts = u64::MAX / 27_000;
        assert_eq!(split, against(Against::Own, 1_350 * parts, 27_000 * parts));
        assert_eq!(impact_bps(whole, split.price), Some(1_000));
        assert_eq!(Reference::own(&[other, both]), split);
        // Read forward or backward, each route costs the same here.
        let costs = Reference::own(&[
            AtSpot { worth: &[], ..both },
            AtSpot {
                worth: &[],
                ..other
            },
        ]);
        assert_eq!(costs, split);
        // No route: a price that takes nothing, and measures nothing.
        let none = Reference::own(&[]);
        assert_eq!(none, against(Against::Own, 0, 0));
        assert_eq!(impact_bps(whole, none.price), None);
    }

    /// A constant product with no fee, as a module answers it: what `v`
    /// in is paid, what it is worth at the spot rate rounded up, and what
    /// `out` costs there rounded down, each the most a u64 holds past
    /// one.
    fn pays(v: u64, x: u128, y: u128) -> u64 {
        (y * u128::from(v) / (x + u128::from(v))) as u64
    }
    fn worth(v: u64, x: u128, y: u128) -> u64 {
        u64::try_from((u128::from(v) * y).div_ceil(x)).unwrap_or(u64::MAX)
    }
    fn cost(out: u64, x: u128, y: u128) -> u64 {
        u64::try_from(u128::from(out) * x / y).unwrap_or(u64::MAX)
    }

    /// **An answer cut at a u64 is no number, and its way is not read.**
    /// A pool of a billion atoms against 1.8 · 10¹⁹ of its output, and a
    /// sale of a hundred times the pool: it is paid 99 hundredths of all
    /// the pool holds, and its amount is worth a hundred times that, past
    /// a u64. Against the most a u64 holds it reads 338 bps and would be
    /// served; forward it is not read at all; backward, what it was paid
    /// costs 990 million atoms of the hundred billion it gave: 9,900 bps,
    /// which is what it lost, and it is declined.
    #[test]
    fn an_answer_cut_at_a_u64_is_no_number() {
        let (x, y) = (1_000_000_000u128, 18_000_000_000_000_000_000u128);
        let amount = 100_000_000_000u64;
        let trade = amounts(amount, pays(amount, x, y));
        assert_eq!(trade.amount_out, 17_821_782_178_217_821_782);
        assert_eq!(worth(amount, x, y), u64::MAX);
        let priced = step(amount, trade.amount_out, 0, Output);
        // As a number, the cut answer reads next to nothing.
        let cut = against(Against::Own, amount, u64::MAX);
        assert_eq!(impact_bps(trade, cut.price), Some(338));
        assert!(check(&[&[priced]], trade, &[cut], Limits::DEFAULT).is_ok());
        // Forward alone: not read, and nothing measured.
        let alone = forward(trade, u64::MAX);
        assert_eq!(alone, against(Against::Own, 0, 0));
        assert_eq!(
            check(&[&[priced]], trade, &[alone], Limits::DEFAULT),
            Err(Declined::ImpactUnknown)
        );
        // With the backward chain: what it lost.
        let costs = cost(trade.amount_out, x, y);
        assert_eq!(costs, 990_099_009);
        let both = AtSpot {
            route: trade,
            worth: &[u64::MAX],
            cost: &[costs],
            proportional: true,
        };
        let own = Reference::own(&[both]);
        assert_eq!(own, against(Against::Own, costs, trade.amount_out));
        assert_eq!(
            check(&[&[priced]], trade, &[own], Limits::DEFAULT),
            Err(Declined::Impact {
                bps: 9_900,
                limit: IMPACT_LIMIT_BPS,
                against: Against::Own,
            })
        );
        // A cut answer in the middle of a route: the second pool's answer
        // for the most a u64 holds is a number, and the chain is not read
        // for that. The route lost 9,950 bps, and read 5,145 forward.
        let (x2, y2) = (18_000_000_000_000_000_000u128, 4_000_000_000_000u128);
        let middle = pays(amount, x, y);
        let route = amounts(amount, pays(middle, x2, y2));
        let chain = [worth(amount, x, y), worth(u64::MAX, x2, y2)];
        assert_eq!(chain[0], u64::MAX);
        assert_ne!(chain[1], u64::MAX);
        assert_eq!(impact_bps(route, amounts(amount, chain[1])), Some(5_145));
        let back = [cost(route.amount_out, x2, y2), 0];
        let back = [back[0], cost(back[0], x, y)];
        let own = Reference::own(&[AtSpot {
            route,
            worth: &chain,
            cost: &back,
            proportional: true,
        }]);
        assert_eq!(own.price, amounts(back[1], route.amount_out));
        assert_eq!(impact_bps(route, own.price), Some(9_950));
        // A cut cost is no number either. In a split each route is read
        // its own way: the sale backward, beside a route read forward. A
        // split's sums are its routes' costs and outputs, and are no
        // number past a u64, or at the most it holds.
        let fine = AtSpot {
            route: amounts(1_000, 900),
            worth: &[1_000],
            cost: &[900],
            proportional: true,
        };
        let whole = amounts(amount + 1_000, trade.amount_out + 900);
        let split = Reference::own(&[both, fine]);
        assert_eq!(split.price, amounts(costs + 900, whole.amount_out));
        let cut_back = AtSpot {
            cost: &[u64::MAX],
            ..fine
        };
        assert_eq!(Reference::own(&[cut_back]).price, amounts(1_000, 1_000));
        let half = u64::MAX / 2 + 1;
        let large = AtSpot {
            route: amounts(10, half),
            worth: &[half],
            cost: &[],
            proportional: true,
        };
        assert_eq!(Reference::own(&[large, large]), against(Against::Own, 0, 0));
        // Past a u64 and 500 more: a sum that wrapped would be 500.
        let small = AtSpot {
            route: amounts(10, 500),
            worth: &[1_000],
            cost: &[],
            proportional: true,
        };
        assert_eq!(
            Reference::own(&[large, large, small]),
            against(Against::Own, 0, 0)
        );
        let just_under = AtSpot {
            route: amounts(10, half - 1),
            worth: &[half - 1],
            ..large
        };
        assert_eq!(
            Reference::own(&[large, just_under]),
            against(Against::Own, 0, 0),
            "the most a u64 holds, as a sum too"
        );
        // One under the most a u64 holds is a number: a worth, read where
        // backward reads more, and a cost, read where the worth is cut.
        let worth_under = AtSpot {
            route: trade,
            worth: &[u64::MAX - 1],
            cost: &[costs],
            proportional: true,
        };
        assert_eq!(
            Reference::own(&[worth_under]).price,
            amounts(amount, u64::MAX - 1)
        );
        let cost_under = AtSpot {
            route: amounts(u64::MAX, 1_000),
            worth: &[u64::MAX],
            cost: &[u64::MAX - 1],
            proportional: true,
        };
        assert_eq!(
            Reference::own(&[cost_under]).price,
            amounts(u64::MAX - 1, 1_000)
        );
    }

    /// **What rounding is left.** Each answer is off by an atom of its own
    /// mint, toward the trader, and a reading keeps it.
    #[test]
    fn a_reading_keeps_the_atom_an_answer_is_rounded_by() {
        // A trade that pins `n` atoms of output on a deep pool, a million
        // of input an atom: forward the worth of what it spends is
        // rounded up to an atom more, and reads 1 / (n + 1). Backward the
        // atoms cost what it spent less the pool's own rounding, which
        // reads nothing, and is not read: the forward way is a number. A
        // half at most, the limit: each is served.
        let (x, y) = (1_000_000_000_000_000u128, 1_000_000_000u128);
        for (n, reads) in [(1u64, 5_000), (2, 3_333), (9, 1_000), (99, 100), (999, 10)] {
            let spent = (x * u128::from(n)).div_ceil(y - u128::from(n)) as u64;
            let trade = amounts(spent, n);
            let ahead = worth(spent, x, y);
            assert_eq!(ahead, n + 1);
            assert_eq!(impact_bps(trade, amounts(cost(n, x, y), n)), Some(0));
            let own = Reference::own(&[AtSpot {
                route: trade,
                worth: &[ahead],
                cost: &[cost(n, x, y)],
                proportional: true,
            }]);
            assert_eq!(own, forward(trade, ahead), "{n}");
            assert_eq!(impact_bps(trade, own.price), Some(reads), "{n}");
            let pinned = step(spent, n, 0, Output);
            assert_eq!(
                check(&[&[pinned]], trade, &[own], HALF).map(|m| m.impact),
                Ok(Some(Impact {
                    bps: reads,
                    against: Against::Own
                })),
                "{n}"
            );
        }
        // Two pools in a row and a middle mint of few atoms: the first
        // pool's answer for the amount is 1.05 atoms, 2 rounded up, and
        // the route is paid one. The second pool prices the two: the
        // route reads 5,001 bps, where it lost 478. Backward its output
        // costs under an atom of the middle mint, which is nothing.
        let (x1, y1) = (1_000_000_000_000u128, 1_000_000u128);
        let (x2, y2) = (5_000u128, 5_000_000_000u128);
        let amount = 1_050_000u64;
        let (ahead, middle) = (worth(amount, x1, y1), pays(amount, x1, y1));
        assert_eq!((ahead, middle), (2, 1));
        let trade = amounts(amount, pays(middle, x2, y2));
        let chain = [ahead, worth(ahead, x2, y2)];
        let back = cost(trade.amount_out, x2, y2);
        assert_eq!(back, 0);
        let own = Reference::own(&[AtSpot {
            route: trade,
            worth: &chain,
            cost: &[back, cost(back, x1, y1)],
            proportional: true,
        }]);
        assert_eq!(own.price, amounts(amount, chain[1]));
        assert_eq!(impact_bps(trade, own.price), Some(5_001));
        // What it lost: its 1,050,000 atoms are worth 1.05 of the middle
        // and 1,050,000 of the output, and it was paid 999,800.
        assert_eq!(trade.amount_out, 999_800);
        assert_eq!(impact_bps(trade, amounts(1_000_000, 1_000_000)), Some(478));
        let steps = [
            step(amount, middle, 0, Output),
            step(middle, trade.amount_out, 0, Output),
        ];
        assert_eq!(
            check(&[&steps], trade, &[own], HALF),
            Err(Declined::Impact {
                bps: 5_001,
                limit: 5_000,
                against: Against::Own,
            })
        );
    }

    /// **When nothing is measured**: a chain with no answer, both ways
    /// cut, or the one way that is valid measuring nothing.
    #[test]
    fn an_own_price_that_measures_nothing() {
        let trade = amounts(1_000, 900);
        let nothing = against(Against::Own, 0, 0);
        let route = AtSpot {
            route: trade,
            worth: &[],
            cost: &[],
            proportional: true,
        };
        // No answer either way; no route.
        assert_eq!(Reference::own(&[route]), nothing);
        assert_eq!(Reference::own(&[]), nothing);
        // Both ways cut.
        let cut = AtSpot {
            worth: &[u64::MAX],
            cost: &[u64::MAX],
            ..route
        };
        assert_eq!(Reference::own(&[cut]), nothing);
        // Forward cut, and a cost of nothing: an output worth under an
        // atom of the input. A price that takes nothing.
        let free = AtSpot {
            worth: &[u64::MAX],
            cost: &[0],
            ..route
        };
        assert_eq!(Reference::own(&[free]).price, amounts(0, 900));
        assert_eq!(impact_bps(trade, Reference::own(&[free]).price), None);
        // A worth of nothing, and no cost: an amount of which a mint
        // leaves nothing. A price that pays nothing.
        let none_left = AtSpot {
            worth: &[0],
            ..route
        };
        assert_eq!(Reference::own(&[none_left]).price, amounts(1_000, 0));
        assert_eq!(impact_bps(trade, Reference::own(&[none_left]).price), None);
        // A route of a split with no price leaves the split with none; a
        // route with one chain is read by it; a route whose output costs
        // nothing lost all it took.
        let fine = AtSpot {
            worth: &[1_000],
            cost: &[900],
            ..route
        };
        let whole = amounts(2_000, 1_800);
        let parts = u64::MAX / 2_000;
        assert_eq!(Reference::own(&[fine, route]), nothing);
        let one_chain = Reference::own(&[fine, AtSpot { worth: &[], ..fine }]);
        assert_eq!(one_chain.price, amounts(1_800 * parts, 1_800 * parts));
        assert_eq!(impact_bps(whole, one_chain.price), Some(1_000));
        let all_lost = Reference::own(&[fine, free]);
        assert_eq!(all_lost.price, amounts(900 * parts, 1_800 * parts));
        assert_eq!(impact_bps(whole, all_lost.price), Some(5_500));
        // So did one worth nothing, and paid nothing.
        let worthless = AtSpot {
            route: amounts(1_000, 0),
            worth: &[0],
            cost: &[],
            proportional: true,
        };
        let all_lost = Reference::own(&[fine, worthless]);
        assert_eq!(impact_bps(amounts(2_000, 900), all_lost.price), Some(5_500));
        assert_eq!(
            check(&[], trade, &[nothing], Limits::DEFAULT),
            Err(Declined::ImpactUnknown)
        );
    }

    /// **A split is read by what its routes lose of all it gives**, each
    /// route against its own price. A deep pool of 10¹⁵ against 10¹⁵ takes
    /// four tenths of a trade of 10¹², and a thin pool priced at 0.6 takes
    /// the rest, nine times its reserve, and loses nine tenths of it. Read
    /// by the worth of its routes the trade lost 4,265 bps, and was served:
    /// at 0.6, what the thin pool takes is worth little, and its loss
    /// counts for little. The same thin pool at the pair's price reads
    /// 5,401 either way and was declined: a worse price turned a decline
    /// into a serve. By what it gives, the trade loses 5,401 at both
    /// prices, and is declined at both.
    ///
    /// A thin pool priced a thousand times under, taking nine tenths, reads
    /// 81 by the worth and 8,100 by what it gives. A small pool priced four
    /// times over, taking two tenths and losing half of them against its
    /// own price, reads 1,006 by what it gives and 2,503 by the worth, and
    /// is served: the trade is paid a fifth more than the deep pool alone
    /// would pay it.
    #[test]
    fn a_split_is_read_by_what_its_routes_lose_of_all_it_gives() {
        // A route of one pool: what it takes and is paid, and its chains.
        let leg = |v: u64, (x, y): (u128, u128)| {
            let out = pays(v, x, y);
            (amounts(v, out), [worth(v, x, y)], [cost(out, x, y)])
        };
        // The whole trade; what it reads; what the worth of its routes
        // reads, as the forward ways added; and the verdict.
        let read = |legs: &[(Amounts, [u64; 1], [u64; 1])]| {
            let routes: Vec<AtSpot<'_>> = legs
                .iter()
                .map(|(route, worth, cost)| AtSpot {
                    route: *route,
                    worth,
                    cost,
                    proportional: true,
                })
                .collect();
            let whole = amounts(
                routes.iter().map(|r| r.route.amount_in).sum(),
                routes.iter().map(|r| r.route.amount_out).sum(),
            );
            let worth = legs.iter().map(|(_, worth, _)| worth[0]).sum();
            let steps: Vec<[Step; 1]> = routes
                .iter()
                .map(|r| [step(r.route.amount_in, r.route.amount_out, 0, Input)])
                .collect();
            let steps: Vec<&[Step]> = steps.iter().map(|steps| &steps[..]).collect();
            let own = Reference::own(&routes);
            (
                whole,
                impact_bps(whole, own.price),
                impact_bps(whole, amounts(whole.amount_in, worth)),
                check(&steps, whole, &[own], HALF).map(|m| m.impact.map(|i| i.bps)),
            )
        };
        let declined = |bps| {
            Err(Declined::Impact {
                bps,
                limit: HALF.impact_bps,
                against: Against::Own,
            })
        };
        let deep = (1_000_000_000_000_000u128, 1_000_000_000_000_000u128);
        let thin = (66_666_666_667u128, 40_000_000_000u128);
        let fair = (66_666_666_667u128, 66_666_666_667u128);
        // The thin pool alone loses nine tenths.
        assert_eq!(read(&[leg(600_000_000_000, thin)]).1, Some(9_000));
        let at_six_tenths = read(&[leg(400_000_000_000, deep), leg(600_000_000_000, thin)]);
        assert_eq!(
            at_six_tenths,
            (
                amounts(1_000_000_000_000, 435_840_063_973),
                Some(5_401),
                Some(4_265),
                declined(5_401),
            )
        );
        let at_the_price = read(&[leg(400_000_000_000, deep), leg(600_000_000_000, fair)]);
        assert_eq!(
            at_the_price,
            (
                amounts(1_000_000_000_000, 459_840_063_974),
                Some(5_401),
                Some(5_401),
                declined(5_401),
            )
        );
        // A thousand times under, taking nine tenths.
        let junk = (100_000_000_000u128, 100_000_000u128);
        assert_eq!(
            read(&[leg(100_000_000_000, deep), leg(900_000_000_000, junk)]),
            (
                amounts(1_000_000_000_000, 100_080_000_999),
                Some(8_100),
                Some(81),
                declined(8_100),
            )
        );
        // Four times over, taking two tenths: served, and paid more than
        // the deep pool alone.
        let over = (200_000_000_000u128, 800_000_000_000u128);
        assert_eq!(read(&[leg(200_000_000_000, over)]).1, Some(5_000));
        assert_eq!(
            read(&[leg(800_000_000_000, deep), leg(200_000_000_000, over)]),
            (
                amounts(1_000_000_000_000, 1_199_360_511_590),
                Some(1_006),
                Some(2_503),
                Ok(Some(1_006)),
            )
        );
        assert_eq!(pays(1_000_000_000_000, deep.0, deep.1), 999_000_999_000);
        // A route paid more than its answer says loses nothing, and makes
        // up for no other: beside one that loses half, it reads a quarter.
        let gain = AtSpot {
            route: amounts(1_000, 1_200),
            worth: &[1_000],
            cost: &[1_200],
            proportional: true,
        };
        let loss = AtSpot {
            route: amounts(1_000, 500),
            worth: &[1_000],
            cost: &[500],
            proportional: true,
        };
        let both = Reference::own(&[gain, loss]);
        let parts = u64::MAX / 2_000;
        assert_eq!(both.price, amounts(1_500 * parts, 1_700 * parts));
        assert_eq!(impact_bps(amounts(2_000, 1_700), both.price), Some(2_500));
    }

    /// **A mint whose fee falls with size is read forward.** A mint that
    /// withholds half of a transfer up to 1,000,000 atoms, and a pool of
    /// 9,000,000 against 9,000,000 that keeps nothing: a sale of 11,000,000
    /// lands 10,000,000 in the pool and is paid 4,736,842. What lands is
    /// worth 10,000,000 at the spot rate: the sale lost 5,263 bps to its
    /// size. Backward, its output costs 4,736,842 at the pool and the
    /// 1,000,000 the mint withholds of that much: 5,736,842 of the
    /// 11,000,000 it gave, 4,784 bps, under the limit. The two lose the
    /// same atoms, forward of what lands and backward of what was sold: a
    /// share smaller by the eleventh the mint withholds.
    #[test]
    fn a_mint_whose_fee_falls_with_size_is_read_forward() {
        let (x, y) = (9_000_000u128, 9_000_000u128);
        let withheld = |v: u64| (v / 2).min(1_000_000);
        let sold = 11_000_000u64;
        let landed = sold - withheld(sold);
        let paid = pays(landed, x, y);
        assert_eq!((landed, paid), (10_000_000, 4_736_842));
        let worth = worth(landed, x, y);
        // The least that lands the output's cost once the mint has its
        // share: a million more, past two million.
        let lands = cost(paid, x, y);
        let costs = lands + 1_000_000;
        assert_eq!(costs - withheld(costs), lands);
        assert_eq!(costs - 1 - withheld(costs - 1), lands - 1);
        assert_eq!(worth - paid, sold - costs);
        let trade = amounts(sold, paid);
        assert_eq!(impact_bps(trade, amounts(sold, worth)), Some(5_263));
        assert_eq!(impact_bps(trade, amounts(costs, paid)), Some(4_784));
        let own = Reference::own(&[AtSpot {
            route: trade,
            worth: &[worth],
            cost: &[costs],
            proportional: false,
        }]);
        assert_eq!(own.price, amounts(sold, worth));
        // What the mint withholds is a fee of the step: 909 bps, under
        // its limit.
        let sale = step(sold, paid, withheld(sold), Input);
        assert_eq!(sale.fee_bps(), 909);
        assert_eq!(
            check(&[&[sale]], trade, &[own], Limits::DEFAULT),
            Err(Declined::Impact {
                bps: 5_263,
                limit: IMPACT_LIMIT_BPS,
                against: Against::Own,
            })
        );
        // Two such sales split over two such pools: each route is read
        // forward too, and the split loses what each does.
        let route = AtSpot {
            route: trade,
            worth: &[worth],
            cost: &[costs],
            proportional: false,
        };
        let both = Reference::own(&[route, route]);
        assert_eq!(
            impact_bps(amounts(2 * sold, 2 * paid), both.price),
            Some(5_263)
        );
        // With its worth cut, the sale has no price: across the mint the
        // backward way is under what it lost, and is not read. Said to
        // cross no mint that withholds, it is read, and served.
        let cut = AtSpot {
            worth: &[u64::MAX],
            ..route
        };
        let unread = Reference::own(&[cut]);
        assert_eq!(impact_bps(trade, unread.price), None);
        assert_eq!(
            check(&[&[sale]], trade, &[unread], Limits::DEFAULT),
            Err(Declined::ImpactUnknown)
        );
        let said = Reference::own(&[AtSpot {
            proportional: true,
            ..cut
        }]);
        assert_eq!(impact_bps(trade, said.price), Some(4_784));
    }

    /// **A route whose worth is cut, across a mint that withholds, has no
    /// price.** A route of two constant products that keep nothing, from
    /// a mint A through a mint B to a mint C, and B withholds a tenth of
    /// each of its two transfers, rounded up, to 5,692,844,741,860,920
    /// atoms at most. The trade gives 740,486,410,490,304 of A and is paid
    /// 9,615,847,117,722,399,626 of C: what it gives is worth more than a
    /// u64 holds of C, and the forward way is cut. It lost 5,443 bps of
    /// what lands in the second pool. Backward, its output costs smaller
    /// amounts of B, of which the mint takes its whole tenth, under the
    /// maximum it reaches at the trade's own: 4,943 bps, which serves it.
    /// A and C withhold nothing, so no share of the input's mint bounds
    /// that. Across a mint that withholds, the cut route has no price, and
    /// the trade is declined as unmeasured.
    #[test]
    fn a_cut_route_across_a_mint_that_withholds_has_no_price() {
        let (x1, y1) = (61_975_035_541_277_962u128, 9_901_926_053_965_794_784u128);
        let (x2, y2) = (90_509_625_866_878_629u128, 17_863_277_151_842_250_210u128);
        let most = 5_692_844_741_860_920u128;
        let withheld = |v: u128| v.div_ceil(10).min(most);
        // The least that leaves `left` once the mint has its share.
        let sent = |left: u128| {
            let (mut lo, mut hi) = (left, left + most + 1);
            while lo < hi {
                let mid = lo + (hi - lo) / 2;
                if mid - withheld(mid) >= left {
                    hi = mid;
                } else {
                    lo = mid + 1;
                }
            }
            lo
        };
        let gives = 740_486_410_490_304u128;
        // B out of the first pool, B into the second, C out of it.
        let out = y1 * gives / (x1 + gives);
        let arrives = out - withheld(out);
        let lands = arrives - withheld(arrives);
        let paid = y2 * lands / (x2 + lands);
        assert_eq!((withheld(out), withheld(arrives)), (most, most));
        assert_eq!(paid, 9_615_847_117_722_399_626);
        // Forward: what it gives is worth, as it arrives, and through the
        // second pool, past a u64.
        let worth = (gives * y1).div_ceil(x1);
        let first = worth - withheld(worth);
        let at_second = first - withheld(first);
        assert!((at_second * y2).div_ceil(x2) > u128::from(u64::MAX));
        // Backward: what must land for the output, what is sent for that,
        // and what that costs at the first pool.
        let middle = sent(paid * x2 / y2);
        let costs = sent(middle) * x1 / y1;
        assert_eq!(
            (first, middle, costs),
            (
                112_616_755_512_550_753,
                54_135_066_384_775_273,
                374_456_130_880_585
            )
        );
        assert_eq!(withheld(middle), middle.div_ceil(10));
        // What it lost, against what lands at the second pool's price.
        let at_price = at_second * y2;
        let lost = mul_div_floor(at_price - paid * x2, 10_000, at_price);
        assert_eq!(lost, Some(5_443));
        let as_u64 = |v: u128| u64::try_from(v).unwrap();
        let trade = amounts(as_u64(gives), as_u64(paid));
        let route = AtSpot {
            route: trade,
            worth: &[as_u64(first), u64::MAX],
            cost: &[as_u64(middle), as_u64(costs)],
            proportional: false,
        };
        let steps = [
            step(trade.amount_in, as_u64(arrives), as_u64(most), Output),
            step(as_u64(arrives), trade.amount_out, as_u64(most), Input),
        ];
        let own = Reference::own(&[route]);
        assert_eq!(
            check(&[&steps], trade, &[own], Limits::DEFAULT),
            Err(Declined::ImpactUnknown)
        );
        // Read backward, it would be served under what it lost.
        let said = Reference::own(&[AtSpot {
            proportional: true,
            ..route
        }]);
        assert_eq!(
            check(&[&steps], trade, &[said], HALF),
            Ok(Measured {
                fee_bps: 973,
                impact: Some(Impact {
                    bps: 4_943,
                    against: Against::Own
                }),
            })
        );
        // In a split it leaves the split with no price either.
        let fine = AtSpot {
            route: amounts(1_000, 900),
            worth: &[1_000],
            cost: &[900],
            proportional: true,
        };
        assert_eq!(
            impact_bps(trade, Reference::own(&[route, fine]).price),
            None
        );
    }

    /// **A reading is never under what the trade lost**, on constant
    /// products of every size: one pool, two in a row, and splits of two
    /// routes whose pools are at any price, with answers cut at a u64
    /// among them. The loss is worked whole, in 256 bits. A route that
    /// reads `r` bps lost less than `(r + 1) / 10⁴` where
    /// `10⁴ · out · x₁ · x₂ > (10⁴ − r − 1) · in · y₁ · y₂`. A split loses
    /// what its routes' outputs cost at their pools' rates short of all it
    /// gives, `1 − (out₁ · x₁ / y₁ + out₂ · x₂ / y₂) / in`; read by the
    /// worth of its routes it is under that on thousands of them.
    #[test]
    fn a_reading_is_never_under_the_loss() {
        use dad_num::U256;
        let mut rng = Xorshift(0x5eed_0000_0000_000a);
        let (mut read, mut cut, mut unread, mut backward) = (0u32, 0u32, 0u32, 0u32);
        for round in 0..40_000 {
            let reserve = |rng: &mut Xorshift| u128::from(rng.sized().max(1));
            let (x1, y1) = (reserve(&mut rng), reserve(&mut rng));
            // One pool, or two: a second of one for one is no pool.
            let (x2, y2) = if round % 2 == 0 {
                (1u128, 1u128)
            } else {
                (reserve(&mut rng), reserve(&mut rng))
            };
            let two = round % 2 == 1;
            let amount = rng.sized().max(1);
            let middle = pays(amount, x1, y1);
            let out = if two { pays(middle, x2, y2) } else { middle };
            if out == 0 {
                continue;
            }
            let trade = amounts(amount, out);
            let ahead = worth(amount, x1, y1);
            let back = if two { cost(out, x2, y2) } else { out };
            let (chain, costs) = if two {
                (
                    vec![ahead, worth(ahead, x2, y2)],
                    vec![back, cost(back, x1, y1)],
                )
            } else {
                (vec![ahead], vec![cost(out, x1, y1)])
            };
            cut += u32::from(chain.contains(&u64::MAX));
            let own = Reference::own(&[AtSpot {
                route: trade,
                worth: &chain,
                cost: &costs,
                proportional: true,
            }]);
            let Some(reads) = impact_bps(trade, own.price) else {
                unread += 1;
                continue;
            };
            read += 1;
            backward += u32::from(own.price == amounts(costs[costs.len() - 1], out));
            if reads >= 9_999 {
                continue;
            }
            let paid = U256::mul3(u128::from(out) * 10_000, x1, x2).unwrap();
            let kept = u128::from(10_000 - reads - 1);
            let at_price = U256::mul3(u128::from(amount) * kept, y1, y2).unwrap();
            assert!(
                paid > at_price,
                "{amount} through {x1}/{y1} and {x2}/{y2}: paid {out}, reads {reads}"
            );
        }
        assert!(
            read > 20_000 && cut > 2_000 && backward > 2_000 && unread > 100,
            "read {read}, with a cut answer {cut}, read backward {backward}, unread {unread}"
        );
        // Splits: each route one pool, the two at any price.
        let (mut splits, mut by_worth_under) = (0u32, 0u32);
        for _ in 0..40_000 {
            let reserve = |rng: &mut Xorshift| u128::from(rng.sized().max(1));
            let pools = [0, 1].map(|_| (reserve(&mut rng), reserve(&mut rng)));
            let takes = [0, 1].map(|_| rng.sized().max(1) >> 1);
            let paid = [0, 1].map(|k| pays(takes[k], pools[k].0, pools[k].1));
            let whole = amounts(takes[0] + takes[1], paid[0] + paid[1]);
            let worths = [0, 1].map(|k| [worth(takes[k], pools[k].0, pools[k].1)]);
            let costs = [0, 1].map(|k| [cost(paid[k], pools[k].0, pools[k].1)]);
            let routes = [0, 1].map(|k| AtSpot {
                route: amounts(takes[k], paid[k]),
                worth: &worths[k],
                cost: &costs[k],
                proportional: true,
            });
            let Some(reads) = impact_bps(whole, Reference::own(&routes).price) else {
                continue;
            };
            splits += 1;
            // Under the loss where `10⁴ · (out₁x₁y₂ + out₂x₂y₁)` is no more
            // than `(10⁴ − r − 1) · in · y₁ · y₂`.
            let ((x1, y1), (x2, y2)) = (pools[0], pools[1]);
            let at_rates = U256::mul3(u128::from(paid[0]) * 10_000, x1, y2)
                .unwrap()
                .checked_add(&U256::mul3(u128::from(paid[1]) * 10_000, x2, y1).unwrap())
                .unwrap();
            let under = |reads: u16| {
                let kept = u128::from(10_000 - reads - 1);
                at_rates <= U256::mul3(u128::from(whole.amount_in) * kept, y1, y2).unwrap()
            };
            assert!(
                reads >= 9_999 || !under(reads),
                "{takes:?} through {pools:?}: paid {paid:?}, reads {reads}"
            );
            let worth = worths[0][0]
                .checked_add(worths[1][0])
                .filter(|&w| w != u64::MAX);
            let by_worth = worth.and_then(|w| impact_bps(whole, amounts(whole.amount_in, w)));
            by_worth_under += u32::from(by_worth.is_some_and(|r| r < 9_999 && under(r)));
        }
        assert!(
            splits > 30_000 && by_worth_under > 5_000,
            "splits read {splits}, under the loss by the worth of their routes {by_worth_under}"
        );
    }

    /// **A fee is a share of the side it was taken from**, to the bps and
    /// rounded down.
    #[test]
    fn a_fee_is_a_share_of_the_side_it_was_taken_from() {
        // Of the input: 1.25% of a billion.
        assert_eq!(step(1_000_000_000, 77, 12_500_000, Input).fee_bps(), 125);
        // Of the output before the fee: 30 kept of 1,000 paid.
        assert_eq!(step(5, 970, 30, Output).fee_bps(), 300);
        // The same numbers on the other side are another share.
        assert_eq!(step(970, 5, 30, Input).fee_bps(), 309);
        // Rounded down.
        assert_eq!(step(1_000_000, 0, 9_999, Input).fee_bps(), 99);
        assert_eq!(step(0, 899_999, 100_001, Output).fee_bps(), 1_000);
        assert_eq!(step(0, 899_900, 100_100, Output).fee_bps(), 1_001);
        // No fee, all fee, and a fee stated over what moved.
        assert_eq!(step(0, 0, 0, Input).fee_bps(), 0);
        assert_eq!(step(7, 7, 0, Output).fee_bps(), 0);
        assert_eq!(step(0, 7, 1, Input).fee_bps(), 10_000);
        assert_eq!(step(7, 0, 1, Output).fee_bps(), 10_000);
        assert_eq!(step(10, 7, 11, Input).fee_bps(), 10_000);
        assert_eq!(step(u64::MAX, u64::MAX, u64::MAX, Output).fee_bps(), 5_000);
        assert_eq!(step(u64::MAX, 0, u64::MAX, Input).fee_bps(), 10_000);
        assert_eq!(step(u64::MAX, 0, u64::MAX - 1, Input).fee_bps(), 9_999);
    }

    /// **The fees of a route compound, from its amounts**: one and two
    /// percent are 2.98, not three, and three steps of a third of a
    /// percent are 99 bps, where each alone reads 33.
    #[test]
    fn the_fees_of_a_route_compound_from_its_amounts() {
        let one = step(1_000_000, 0, 10_000, Input);
        let two = step(0, 980_000, 20_000, Output);
        assert_eq!((one.fee_bps(), two.fee_bps()), (100, 200));
        assert_eq!(route_fee_bps(&[]), 0);
        assert_eq!(route_fee_bps(&[one]), 100);
        assert_eq!(route_fee_bps(&[one, two]), 298);
        assert_eq!(route_fee_bps(&[two, one]), 298);
        assert_eq!(route_fee_bps(&[one, two, DEAR]), 6_119);
        assert_eq!(route_fee_bps(&[step(1, 0, 1, Input), one]), 10_000);
        let third = step(3_000_000, 0, 10_000, Input);
        assert_eq!(third.fee_bps(), 33);
        assert_eq!(route_fee_bps(&[third, third, third]), 99);
        assert_eq!(route_fee_bps(&[cheap(30), cheap(2_000), cheap(30)]), 2_047);
        // Any number of steps, against the product in whole numbers.
        let mut rng = Xorshift(0x5eed_0000_0000_0009);
        for _ in 0..20_000 {
            let n = 1 + (rng.next() % 9) as usize;
            let steps: Vec<Step> = (0..n)
                .map(|_| cheap(rng.next() % [40, 400, 10_001][(rng.next() % 3) as usize]))
                .collect();
            let left: u128 = steps
                .iter()
                .map(|s| 10_000 - u128::from(s.fee_bps()))
                .product();
            let exact = 10_000 - left.div_ceil(10_000u128.pow(n as u32 - 1)) as u16;
            assert_eq!(route_fee_bps(&steps), exact, "{steps:?}");
        }
        assert_eq!(route_fee_bps(&[cheap(125); 10]), 1_181);
        assert_eq!(route_fee_bps(&[cheap(1); 32]), 31);
        assert_eq!(route_fee_bps(&[cheap(5_000); 19]), 9_999);
        assert_eq!(route_fee_bps(&[cheap(0); 40]), 0);
        assert_eq!(route_fee_bps(&[cheap(10_000); 40]), 10_000);
    }

    /// **The routes of a split count by what each takes**: two routes at
    /// one percent are one percent, not two; a route with a tenth of the
    /// input and a fee of a half adds five percent to the rest's nothing.
    #[test]
    fn the_routes_of_a_split_count_by_what_each_takes() {
        let one = step(1_000_000, 0, 10_000, Input);
        assert_eq!(trade_fee_bps(&[&[one], &[one]]), 100);
        assert_eq!(trade_fee_bps(&[&[one, one], &[one]]), 149);
        let free = step(900_000, 0, 0, Input);
        let half = step(100_000, 0, 50_000, Input);
        assert_eq!(trade_fee_bps(&[&[free], &[half]]), 500);
        assert_eq!(trade_fee_bps(&[&[half], &[free]]), 500);
        // A route of no steps, and no route at all.
        assert_eq!(trade_fee_bps(&[&[], &[one]]), 100);
        assert_eq!(trade_fee_bps(&[]), 0);
        assert_eq!(trade_fee_bps(&[&[]]), 0);
        // The largest inputs there are, and more routes than a split has.
        let most = step(u64::MAX, 0, u64::MAX / 4, Input);
        assert_eq!(trade_fee_bps(&[&[most], &[most], &[most]]), 2_499);
        let half_kept = step(u64::MAX, 0, u64::MAX / 2, Input);
        assert_eq!(trade_fee_bps(&[&[half_kept][..]; 40]), 4_999);
        // A fee never reads higher than it is: a third of the input free
        // and two thirds at an atom short of three quarters are an atom
        // short of a half.
        let quarter_kept = step(
            4_000_000_000_000_000_000,
            0,
            2_999_999_999_999_999_999,
            Input,
        );
        let free_third = step(2_000_000_000_000_000_000, 0, 0, Input);
        assert_eq!(quarter_kept.fee_bps(), 7_499);
        assert_eq!(trade_fee_bps(&[&[free_third], &[quarter_kept]]), 4_999);
        // Held to the limit as one trade, and the step named is the one
        // that keeps the largest share of what it moved.
        let trade = amounts(1_000_000, 1);
        let own = against(Against::Own, 1_000_000, 1);
        assert_eq!(
            check(&[&[free], &[half]], trade, &[own], Limits::DEFAULT),
            Ok(Measured {
                fee_bps: 500,
                impact: Some(Impact {
                    bps: 0,
                    against: Against::Own
                }),
            })
        );
        let more = step(250_000, 0, 125_000, Input);
        let rest = step(750_000, 0, 7_500, Input);
        assert_eq!(
            check(
                &[&[rest, one], &[more, one]],
                trade,
                &[own],
                Limits::DEFAULT
            ),
            Err(Declined::Fee {
                bps: 1_411,
                limit: 1_000,
                route: 1,
                step: 0,
                step_bps: 5_000,
            })
        );
    }

    /// **A venue that charges the limit is not over it on a small
    /// amount.** A tenth, rounded up, of eleven atoms is two: the fee
    /// reads eighteen percent, and is served at a limit of ten, because
    /// the atoms a venue rounds up are not held against it. Of eleven
    /// thousand atoms, the tenth with five more is served and with six
    /// more is over.
    #[test]
    fn a_fee_at_the_limit_is_not_over_it_for_its_rounding() {
        assert_eq!(FEE_SLACK, 4);
        let reference = against(Against::Own, 1, 1);
        let held = |fee: u64, moved: u64| {
            check(
                &[&[step(moved, 0, fee, Input)]],
                amounts(moved, moved),
                &[reference],
                Limits::DEFAULT,
            )
            .map(|measured| measured.fee_bps)
        };
        assert_eq!(held(2, 11), Ok(1_818));
        assert_eq!(held(5, 11), Ok(4_545), "one atom held of eleven");
        assert!(matches!(held(6, 11), Err(Declined::Fee { bps: 5_454, .. })));
        // On eleven thousand atoms: 1,100 is the tenth, four more are the
        // rounding, and the share that is over is the first to read 1,001.
        assert_eq!(held(1_104, 11_000), Ok(1_003));
        assert_eq!(held(1_105, 11_000), Ok(1_004));
        assert!(matches!(
            held(1_106, 11_000),
            Err(Declined::Fee { bps: 1_005, .. })
        ));
        // The same on the output side.
        let out = step(700, 9_895, 1_105, Output);
        assert_eq!(out.fee_bps(), 1_004);
        assert!(check(&[&[out]], amounts(1, 1), &[reference], Limits::DEFAULT).is_ok());
        let over = step(700, 9_894, 1_106, Output);
        assert!(check(&[&[over]], amounts(1, 1), &[reference], Limits::DEFAULT).is_err());
        // A route with steps that states no input, alone or beside one
        // that does: the dearest route is the trade's.
        let stated = step(1_000_000, 0, 0, Input);
        assert_eq!(
            trade_fee_bps(&[&[stated], &[step(0, 100, 900, Output)]]),
            9_000
        );
        assert_eq!(
            trade_fee_bps(&[&[step(0, 100, 900, Output)], &[stated]]),
            9_000
        );
        assert_eq!(trade_fee_bps(&[&[stated], &[]]), 0);
        let (no_in, no_in_over) = (step(0, 9_895, 1_105, Output), step(0, 9_894, 1_106, Output));
        assert_eq!(trade_fee_bps(&[&[no_in], &[no_in_over]]), 1_005);
        assert!(check(&[&[no_in]], amounts(1, 1), &[reference], Limits::DEFAULT).is_ok());
        assert!(check(
            &[&[no_in], &[no_in_over]],
            amounts(1, 1),
            &[reference],
            Limits::DEFAULT
        )
        .is_err());
        // Each step has its own atoms.
        let small = step(1_000, 0, 54, Input);
        assert_eq!(route_fee_bps(&[small, small]), 1_050);
        assert!(check(
            &[&[small, small]],
            amounts(1, 1),
            &[reference],
            Limits::DEFAULT
        )
        .is_ok());
        let smaller = step(1_000, 0, 56, Input);
        assert!(check(
            &[&[smaller, smaller]],
            amounts(1, 1),
            &[reference],
            Limits::DEFAULT
        )
        .is_err());
    }

    /// **The impact is what a unit of input pays, against a price**, to
    /// the bps and rounded down; nothing where the trade pays as well or
    /// better, and not known where there is no price to compare.
    #[test]
    fn the_impact_is_what_a_unit_pays_against_a_price() {
        // The price is 2 for 1; the trade pays 1,500 for 1,000.
        assert_eq!(
            impact_bps(amounts(1_000, 1_500), amounts(1, 2)),
            Some(2_500)
        );
        assert_eq!(impact_bps(amounts(1_000, 2_000), amounts(1, 2)), Some(0));
        assert_eq!(impact_bps(amounts(1_000, 2_600), amounts(1, 2)), Some(0));
        assert_eq!(impact_bps(amounts(1_000, 0), amounts(1, 2)), Some(10_000));
        // Rounded down: a third lost is 3,333, and one atom of a million
        // under the price is nothing yet.
        assert_eq!(impact_bps(amounts(3, 2), amounts(1, 1)), Some(3_333));
        assert_eq!(
            impact_bps(amounts(1_000_000, 999_999), amounts(1, 1)),
            Some(0)
        );
        assert_eq!(
            impact_bps(amounts(1_000_000, 999_900), amounts(1, 1)),
            Some(1)
        );
        // No price to compare.
        assert_eq!(impact_bps(amounts(1_000, 1_500), amounts(0, 2)), None);
        assert_eq!(impact_bps(amounts(1_000, 1_500), amounts(1, 0)), None);
        assert_eq!(impact_bps(amounts(0, 1_500), amounts(1, 2)), None);
        // The largest amounts there are.
        let most = amounts(u64::MAX, u64::MAX);
        assert_eq!(impact_bps(most, most), Some(0));
        assert_eq!(
            impact_bps(amounts(u64::MAX, 1), amounts(1, u64::MAX)),
            Some(9_999)
        );
        assert_eq!(
            impact_bps(amounts(u64::MAX, u64::MAX / 2), most),
            Some(5_000)
        );
    }

    /// **A limit is met by a measure equal to it**, and one bps over
    /// declines. Both over: the fee is the reason.
    #[test]
    fn a_limit_is_met_by_a_measure_equal_to_it() {
        let reference = against(Against::Stated, 1, 1);
        // A fee of so many bps, and the atoms of its rounding.
        let charged = |bps: u64| Step {
            fee: cheap(bps).fee + FEE_SLACK,
            ..cheap(bps)
        };
        let at = |fee_bps: u64, lost_bps: u64| {
            check(
                &[&[charged(fee_bps)]],
                amounts(10_000, 10_000 - lost_bps),
                &[reference],
                HALF,
            )
        };
        let impact = |bps| {
            Some(Impact {
                bps,
                against: Against::Stated,
            })
        };
        assert_eq!(
            at(1_000, 5_000),
            Ok(Measured {
                fee_bps: 1_000,
                impact: impact(5_000)
            })
        );
        assert!(matches!(
            at(1_001, 5_000),
            Err(Declined::Fee {
                bps: 1_001,
                limit: 1_000,
                ..
            })
        ));
        assert_eq!(
            at(1_000, 5_001),
            Err(Declined::Impact {
                bps: 5_001,
                limit: 5_000,
                against: Against::Stated
            })
        );
        assert!(matches!(at(1_001, 5_001), Err(Declined::Fee { .. })));
        // Of steps that keep the same share, the first is the one named.
        let twice = [charged(2_000), charged(2_000)];
        assert!(matches!(
            check(&[&twice], amounts(1, 1), &[reference], Limits::DEFAULT),
            Err(Declined::Fee {
                bps: 3_600,
                step: 0,
                step_bps: 2_000,
                ..
            })
        ));
        // The step named is the one that keeps the largest share, however
        // small, wherever it is; of steps that all keep under a bps, the
        // first of the first route.
        let nothing = Limits {
            fee_bps: 0,
            ..Limits::DEFAULT
        };
        let half_a_bps = || step(1_000_000_000, 0, 50_000 + FEE_SLACK, Input);
        let named = |routes: &[&[Step]]| match check(routes, amounts(1, 1), &[reference], nothing) {
            Err(Declined::Fee {
                bps,
                route,
                step,
                step_bps,
                ..
            }) => (bps, route, step, step_bps),
            other => panic!("{other:?}"),
        };
        let free = cheap(0);
        assert_eq!(named(&[&[], &[free, charged(1)]]), (1, 1, 1, 1));
        assert_eq!(
            named(&[&[], &[half_a_bps(), half_a_bps(), half_a_bps()]]),
            (1, 1, 0, 0)
        );
        assert_eq!(half_a_bps().fee_bps(), 0);
        assert_eq!(
            named(&[&[free, half_a_bps(), half_a_bps(), half_a_bps()], &[]]),
            (1, 0, 0, 0)
        );
        // Of impacts that are equal, the first reference's.
        let two = [against(Against::Own, 2, 2), reference];
        assert_eq!(
            check(&[&[]], amounts(4, 3), &two, HALF).unwrap().impact,
            Some(Impact {
                bps: 2_500,
                against: Against::Own
            })
        );
    }

    /// The limits a request has when it says nothing, the ones that
    /// decline nothing, and the labels.
    #[test]
    fn the_limits_and_the_labels() {
        assert_eq!(Limits::default(), Limits::DEFAULT);
        assert_eq!(
            (
                Limits::DEFAULT.fee_bps,
                Limits::DEFAULT.impact_bps,
                Limits::DEFAULT.unknown_impact
            ),
            (1_000, 1_000, false)
        );
        let all_fee = step(1, 0, 1 + FEE_SLACK, Input);
        let nothing_paid = amounts(1, 0);
        let reference = against(Against::Stated, 1, 1);
        assert_eq!(
            check(&[&[all_fee]], nothing_paid, &[reference], Limits::NONE),
            Ok(Measured {
                fee_bps: 10_000,
                impact: Some(Impact {
                    bps: 10_000,
                    against: Against::Stated
                }),
            })
        );
        assert!(check(&[&[all_fee]], nothing_paid, &[], Limits::NONE).is_ok());
        // A limit over the whole declines nothing either.
        let over = Limits {
            fee_bps: u16::MAX,
            impact_bps: u16::MAX,
            unknown_impact: true,
        };
        assert!(check(&[&[all_fee]], nothing_paid, &[reference], over).is_ok());
        let declines = [
            Declined::Fee {
                bps: 1,
                limit: 0,
                route: 0,
                step: 0,
                step_bps: 1,
            },
            Declined::Impact {
                bps: 1,
                limit: 0,
                against: Against::Own,
            },
            Declined::ImpactUnknown,
        ];
        assert_eq!(declines.map(|d| d.label()), Declined::LABELS);
        assert_eq!(
            Declined::LABELS,
            ["fee_over_limit", "impact_over_limit", "impact_unknown"]
        );
        assert_eq!(
            [
                Against::Own,
                Against::Stopped,
                Against::Pair,
                Against::Stated
            ]
            .map(Against::label),
            ["own", "stopped", "pair", "stated"]
        );
    }

    /// A deterministic generator: xorshift64, no dependency.
    struct Xorshift(u64);

    impl Xorshift {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// A number of up to 64 bits, of any size under that.
        fn sized(&mut self) -> u64 {
            let width = 1 + self.next() % 64;
            self.next() >> (64 - width)
        }
    }

    /// **Whatever the numbers, the measures are shares and move the right
    /// way**: a larger fee is never a smaller share, a larger output never
    /// a larger impact, and what [`check`] answers is what the measures
    /// say against the limits.
    #[test]
    fn whatever_the_numbers_the_measures_are_shares() {
        let mut rng = Xorshift(0x5eed_0000_0000_0008);
        let (mut served, mut by_fee, mut by_impact, mut unknown, mut not_known) =
            (0u32, 0u32, 0u32, 0u32, 0u32);
        for round in 0..200_000u32 {
            let side = if round % 2 == 0 { Input } else { Output };
            let one = step(
                rng.sized(),
                rng.sized(),
                rng.sized() >> (rng.next() % 16),
                side,
            );
            let bps = one.fee_bps();
            assert!(bps <= 10_000, "{one:?}");
            let more = Step {
                fee: one.fee.saturating_add(1 + rng.sized() % 1_000),
                ..one
            };
            assert!(more.fee_bps() >= bps, "{one:?} {more:?}");
            let trade = amounts(rng.sized(), rng.sized());
            let price = amounts(rng.sized(), rng.sized());
            let impact = impact_bps(trade, price);
            assert!(impact.is_none_or(|i| i <= 10_000), "{trade:?} {price:?}");
            let better = amounts(
                trade.amount_in,
                trade.amount_out.saturating_add(rng.sized()),
            );
            assert!(impact_bps(better, price) <= impact, "{trade:?} {price:?}");
            let limits = Limits {
                fee_bps: (rng.next() % 12_000) as u16,
                impact_bps: (rng.next() % 12_000) as u16,
                unknown_impact: rng.next().is_multiple_of(2),
            };
            let first = [one, step(rng.sized(), rng.sized(), rng.sized() >> 20, side)];
            let second = [step(rng.sized(), rng.sized(), rng.sized() >> 24, Input)];
            let routes: [&[Step]; 2] = [&first, &second];
            let fee = trade_fee_bps(&routes);
            // A split's fee is between its routes' fees; where a route
            // states no input, it is the dearest's.
            let each = [route_fee_bps(&first), route_fee_bps(&second)];
            if routes.iter().any(|route| route[0].amount_in == 0) {
                assert_eq!(fee, each[0].max(each[1]), "{routes:?}");
            } else {
                assert!(
                    (each[0].min(each[1])..=each[0].max(each[1])).contains(&fee),
                    "{routes:?}"
                );
            }
            let reference = against(Against::Stated, price.amount_in, price.amount_out);
            match check(&routes, trade, &[reference], limits) {
                Ok(measured) => {
                    assert_eq!(measured.fee_bps, fee);
                    assert_eq!(measured.impact.map(|i| i.bps), impact);
                    assert!(impact.is_some() || limits.unknown_impact);
                    assert!(impact.is_none_or(|i| i <= limits.impact_bps));
                    served += 1;
                    not_known += u32::from(impact.is_none());
                }
                Err(Declined::Fee {
                    bps,
                    limit,
                    route,
                    step,
                    step_bps,
                }) => {
                    assert_eq!((bps, limit), (fee, limits.fee_bps));
                    assert!(bps > limit);
                    assert_eq!(routes[route][step].fee_bps(), step_bps);
                    assert!(routes
                        .iter()
                        .flat_map(|r| r.iter())
                        .all(|s| s.fee_bps() <= step_bps));
                    by_fee += 1;
                }
                Err(Declined::Impact { bps, limit, .. }) => {
                    assert_eq!((Some(bps), limit), (impact, limits.impact_bps));
                    assert!(bps > limit);
                    by_impact += 1;
                }
                Err(Declined::ImpactUnknown) => {
                    assert!(impact.is_none() && !limits.unknown_impact);
                    unknown += 1;
                }
            }
        }
        assert_eq!(
            (served, by_fee, by_impact, unknown, not_known),
            (88_065, 49_860, 58_510, 3_565, 3_577),
            "served, declined for the fee, for the impact, for an impact not known; served with \
             no impact known"
        );
    }
}
