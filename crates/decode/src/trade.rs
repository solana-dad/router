//! **The trades of a transaction** (L2): what each wallet bought or
//! sold, in atoms, read from the legs the decoders wrote, the legs read
//! from the transfers of programs no decoder reads, and the transaction's
//! balances.
//!
//! In this order ([`crate::Decoders::decode`] does it after the
//! decoders):
//!
//! 1. **Legs from transfers** ([`mod@crate::generic`]): a call of a
//!    program no decoder reads, which moved two mints across, is a leg of
//!    its own ([`Source::Transfers`]).
//! 2. **Layers** ([`mod@crate::layer`]): a leg under an aggregator's call
//!    that wrote legs of its own is a hop of that route, never counted
//!    again ([`Role::Hop`]), and gives the route's leg of its venue and
//!    mints its pool; a leg read from the transfers of a call with legs
//!    under it, or under a decoder's leg, says the same swap again
//!    ([`Role::Restated`]); one that moves under a thousandth of what
//!    another leg moves of one of its mints is no swap ([`Role::Dust`]).
//! 3. **The wallet of each leg** ([`mod@crate::attribution`]): as the
//!    instructions name it.
//! 4. **The trades**: each route a wallet's legs make, in the order they
//!    ran (legs that spend what an earlier one paid out, and branches of
//!    one split), from what its first leg paid to what its last got: a
//!    wallet's swaps that do not chain are trades of their own, and legs
//!    linked that make no clean route (a fork, a loop back through the
//!    start or the end mint, a round trip) a trade a leg with a quote
//!    side ([`Part::Leg`]). Its base
//!    and quote by
//!    the quotes of [`crate::Decoders::with_quotes`]; a route between two
//!    tokens through a quote, its sale and its buy; and where its balances
//!    moved more of both sides than its legs did, at their rate, a branch
//!    no decoder read ([`Unread`]).
//! 5. **The main trade**: the fee payer's first, else the first; the
//!    others are its co-trades.
//! 6. **Funding candidates and holder edges** ([`mod@crate::generic`]),
//!    the accounts emptied into a wallet among them ([`mod@crate::emptied`]).
//!
//! A trade stands on the calls of its legs, and on who called whom under
//! their instructions: where that was guessed ([`Heights::Guessed`]), the
//! trade says so ([`Trade::heights`]) and its reader decides what to do
//! with it. Under a guess, a leg after a route's call in its instruction
//! is a hop where it matches one of the route's legs not yet matched, by
//! venue and mints ([`mod@crate::layer`]): a swap a bot ran beside the
//! route on another venue or mints stays a trade, and one on the very
//! venue and mints of a hop is taken for that hop, as no tree tells them
//! apart.

use solana_address::Address;

use crate::balance::OwnerChange;
use crate::decode::{Kind, Undecoded};
use crate::emptied::Emptied;
use crate::record::{Leg, Records, Side};
use crate::registry::Decoders;
use crate::transfer::Transfer;
use crate::tx::{CallAt, Tx};
use crate::walk::{Heights, Walk, NATIVE_DECIMALS, NATIVE_MINT};
use crate::{attribution, generic, layer, route};

/// **Where a leg came from.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Source {
    /// A decoder of that kind wrote it.
    Decoder(Kind),
    /// It was read from the transfers of a call of a program no decoder
    /// reads, or that its decoder gave back for want of its logs
    /// ([`mod@crate::generic`]).
    Transfers,
}

/// **What a leg is to the trades.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// One of the legs the trades are made of.
    Trade,
    /// A venue's leg under the call of an aggregator whose own legs are
    /// the trades: it says a hop's pool, and is not counted again.
    Hop { route: CallAt },
    /// Read from transfers, of a call with another leg under it (a
    /// route's own moves around its hops), or under the call of a
    /// decoder's leg (part of that leg's swap): a swap said again. A leg
    /// read from transfers under another such leg is not restated by it.
    Restated,
    /// Read from transfers, and moving under a thousandth of what another
    /// leg moves of one of its mints: a fee or a keeper's, no swap.
    Dust,
}

/// **Why a leg is its wallet's.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Attribution {
    /// The wallet its instruction names as the swap's trader: the signer,
    /// a wallet a relayer or a bundler signed for.
    Named,
    /// The owner an [`crate::Agent`] record names for that trader: a limit
    /// order's owner, a position's holder.
    Agent,
    /// The one owner the named trader handed what it bought to, or that
    /// handed it what it sold, keeping none: the trader was an account
    /// between the wallet and the venue. Or the one signer it traded for
    /// less a cut: that paid most of what its route sold, and got most of
    /// what it bought.
    PassedOn,
}

/// **A leg as the trades read it.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TradeLeg {
    /// The record, its pool given by a hop where it is an aggregator's.
    pub leg: Leg,
    pub source: Source,
    pub role: Role,
    /// The wallet it is the trade of, for a leg of [`Role::Trade`]; the
    /// named trader for the others.
    pub wallet: Address,
    pub by: Attribution,
}

/// Which way a trade went on its base.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Direction {
    Buy,
    Sell,
}

/// **What part of a wallet's swap a trade is.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    /// All of it.
    Whole,
    /// A route between two tokens, neither a quote, through a quote: the
    /// sale of what it started from, for that quote.
    Sale,
    /// The same route's buy of what it ended in, with that quote.
    Buy,
    /// One leg of a wallet's legs that make no one clean route (they fork,
    /// or a leg pays out the mint they start from or takes in the one they
    /// end in, as a round trip does): the leg's own swap, booked where one
    /// of its sides is a quote. No branch is read of it.
    Leg,
    /// Such a leg that is part of a round trip: its legs start and end in
    /// one mint, or what it pays out comes back through them to what it
    /// took in (the buy and the sale of a loop beside another swap, not
    /// that other swap).
    RoundTrip,
}

/// **The reserves of a trade's pool after it**, as its venue states
/// them: of the base, and of the pool's other mint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolReserves {
    pub base: u64,
    pub other: u64,
    pub other_mint: Address,
}

/// **A branch of a trade that no leg reads**: what the wallet's balances
/// moved of the base and the quote beyond what its legs did, at the legs'
/// rate, less what the wallet moved itself at the top level. The trade
/// books the balances' amounts. Its quote holds whatever else the wallet
/// moved of the quote inside programs' calls: a tip or a fee a program
/// took, rent for an account the wallet does not own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unread {
    pub base: u64,
    pub quote: u64,
}

/// **One wallet's trade**, in atoms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trade {
    pub wallet: Address,
    /// Why the leg that moved its base is its wallet's.
    pub by: Attribution,
    pub direction: Direction,
    pub part: Part,
    /// What it bought or sold, and what the leg that moved it names of it.
    pub base: Side,
    /// What it paid or got for it.
    pub quote: Side,
    /// The program, pool and call of the leg that moved its base: on a buy
    /// the last leg that paid it out, on a sale the first that took it.
    pub program: Address,
    pub pool: Option<Address>,
    pub at: CallAt,
    /// The program of the top-level instruction that ran that leg, where
    /// it is not the venue's own: the route or the bot the wallet called.
    /// The top-level program is `route.unwrap_or(program)`.
    pub route: Option<Address>,
    /// That leg's pool's reserves after it, where its venue states them.
    pub reserves: Option<PoolReserves>,
    pub unread: Option<Unread>,
    /// Where who called whom under its legs' instructions was read from:
    /// [`Heights::Guessed`] where any of them was guessed.
    pub heights: Heights,
    /// Its legs: a range of [`Trades::of`].
    pub(crate) legs: (u32, u32),
}

/// **What the trades are read from**, of one transaction.
pub(crate) struct In<'a> {
    pub tx: &'a Tx<'a>,
    pub walk: &'a Walk,
    pub of: &'a [u16],
    pub transfers: &'a [Transfer],
    pub emptied: &'a [Emptied],
    pub by_owner: &'a [OwnerChange],
    pub records: &'a Records,
    /// The calls of registered programs that gave nothing, and why.
    pub undecoded: &'a [(CallAt, Undecoded)],
    pub decoders: &'a Decoders,
}

impl In<'_> {
    /// What `owner` gained of `mint` (lamports, its own and its token
    /// accounts', for the native mint, the fee added back where it paid
    /// it), or lost.
    pub fn net(&self, owner: &Address, mint: &Address) -> i128 {
        let of = |m: Option<Address>| {
            self.by_owner
                .binary_search_by(|c| (c.owner, c.mint).cmp(&(*owner, m)))
                .map_or(0, |i| self.by_owner[i].delta)
        };
        if *mint == NATIVE_MINT {
            let fee = if self.tx.payer() == Some(owner) {
                i128::from(self.tx.fee)
            } else {
                0
            };
            of(None) + fee
        } else {
            of(Some(*mint))
        }
    }

    /// The heights of the instruction `outer`.
    pub fn heights(&self, outer: u16) -> Heights {
        self.walk
            .heights
            .get(outer as usize)
            .copied()
            .unwrap_or(Heights::Guessed)
    }

    /// The decimals of `mint`, as the transaction's balances say them.
    pub fn decimals(&self, mint: &Address) -> Option<u8> {
        if *mint == NATIVE_MINT {
            return Some(NATIVE_DECIMALS);
        }
        self.tx
            .tokens
            .unwrap_or_default()
            .iter()
            .find(|b| b.mint == *mint)
            .map(|b| b.decimals)
    }
}

/// **The lists the trades are read into**, kept from one transaction to
/// the next.
#[derive(Debug, Default)]
pub(crate) struct Trades {
    pub legs: Vec<TradeLeg>,
    pub trades: Vec<Trade>,
    /// The legs of each trade, by their places in `legs`.
    pub of: Vec<u32>,
    pub main: Option<u32>,
    /// Transfers, by their places: funding candidates and holder edges.
    pub funding: Vec<u32>,
    /// Accounts emptied, by their places: funding candidates.
    pub funding_emptied: Vec<u32>,
    pub edges: Vec<u32>,
    /// The keys the System program made a program's account.
    pub made: Vec<u8>,
    pub(crate) group: Vec<u32>,
    /// The legs of one wallet, and the first leg of each one's route.
    pub(crate) mine: Vec<u32>,
    pub(crate) root: Vec<u32>,
    /// The legs a leg's payout reaches, for [`on_cycle`].
    pub(crate) seen: Vec<bool>,
    pub(crate) wallets: Vec<Address>,
    pub(crate) used: Vec<bool>,
}

impl Trades {
    pub fn clear(&mut self) {
        self.legs.clear();
        self.trades.clear();
        self.of.clear();
        self.main = None;
        self.funding.clear();
        self.funding_emptied.clear();
        self.edges.clear();
        self.made.clear();
        self.group.clear();
        self.mine.clear();
        self.root.clear();
        self.seen.clear();
        self.wallets.clear();
        self.used.clear();
    }
}

/// **Reads the trades of the transaction `x` is of** into `t`.
pub(crate) fn read(x: &In<'_>, t: &mut Trades) {
    for leg in x.records.legs() {
        let kind = x
            .walk
            .index(leg.at)
            .and_then(|i| x.tx.calls.get(i as usize))
            .and_then(|c| x.tx.key(c.program))
            .and_then(|p| x.decoders.kind(p))
            .unwrap_or(Kind::Venue);
        t.legs.push(TradeLeg {
            leg: *leg,
            source: Source::Decoder(kind),
            role: Role::Trade,
            wallet: leg.trader,
            by: Attribution::Named,
        });
    }
    generic::swaps(x, &mut t.legs, &mut t.group);
    in_order(&mut t.legs);
    layer::layer(x, &mut t.legs, &mut t.used);
    attribution::attribute(x, &mut t.legs);
    trades(x, t);
    let payer = x.tx.payer();
    t.main = t
        .trades
        .iter()
        .position(|tr| Some(&tr.wallet) == payer)
        .or((!t.trades.is_empty()).then_some(0))
        .map(|i| i as u32);
    generic::made(x, &mut t.made);
    generic::funding(x, &t.legs, &t.made, &mut t.funding);
    generic::funding_emptied(x, &t.legs, &t.made, &mut t.funding_emptied);
    generic::edges(x, &t.legs, &t.made, &mut t.edges);
}

/// Puts `legs` in the order their calls ran, a call's legs in the order
/// written: a stable sort in place, which asks the allocator for nothing.
/// The decoders' legs and those read from transfers are each in order
/// already; this merges them.
fn in_order(legs: &mut [TradeLeg]) {
    for i in 1..legs.len() {
        let mut j = i;
        while j > 0 && legs[j - 1].leg.at > legs[j].leg.at {
            legs.swap(j - 1, j);
            j -= 1;
        }
    }
}

/// The trades of each wallet, in the order of its first leg: one for
/// each route its legs make ([`routes`]).
fn trades(x: &In<'_>, t: &mut Trades) {
    t.wallets.clear();
    for l in t.legs.iter().filter(|l| l.role == Role::Trade) {
        if !t.wallets.contains(&l.wallet) {
            t.wallets.push(l.wallet);
        }
    }
    for w in 0..t.wallets.len() {
        let wallet = t.wallets[w];
        t.mine.clear();
        t.mine.extend(
            t.legs
                .iter()
                .enumerate()
                .filter(|(_, l)| l.role == Role::Trade && l.wallet == wallet)
                .map(|(i, _)| i as u32),
        );
        routes(&t.legs, &t.mine, &mut t.root);
        for first in 0..t.mine.len() {
            if t.root[first] != first as u32 {
                continue;
            }
            t.group.clear();
            t.group.extend(
                (0..t.mine.len())
                    .filter(|&k| t.root[k] == first as u32)
                    .map(|k| t.mine[k]),
            );
            if is_route(&t.legs, &t.group) {
                of_wallet(x, t, wallet, Part::Whole);
                continue;
            }
            // No one clean route: each leg with a quote side is a trade,
            // marked where it is part of a round trip.
            let circle = {
                let (start, end) = (t.group[0], t.group[t.group.len() - 1]);
                t.legs[start as usize].leg.input.mint == t.legs[end as usize].leg.output.mint
            };
            for k in 0..t.mine.len() {
                let l = &t.legs[t.mine[k] as usize].leg;
                let quoted = rank(x, &l.input.mint).is_some() || rank(x, &l.output.mint).is_some();
                if t.root[k] == first as u32 && quoted {
                    let round =
                        circle || on_cycle(&t.legs, &t.mine, &t.root, first as u32, k, &mut t.seen);
                    t.group.clear();
                    t.group.push(t.mine[k]);
                    let part = if round { Part::RoundTrip } else { Part::Leg };
                    of_wallet(x, t, wallet, part);
                }
            }
        }
    }
}

/// **The routes a wallet's legs make**: `root[k]` is the first leg of
/// the route the leg `mine[k]` is part of. A leg is part of an earlier
/// leg's route where it spends what that leg paid out (the next hop), or
/// where it swaps the same two mints the same way (another branch of a
/// split); and two routes from one mint to one mint are one. A wallet's
/// swaps that do not chain (two tokens bought, two sold, one bought with
/// SOL and one with USDC) are as many routes. Legs linked that make no
/// clean route are booked a leg at a time ([`is_route`]).
pub(crate) fn routes(legs: &[TradeLeg], mine: &[u32], root: &mut Vec<u32>) {
    let n = mine.len();
    root.clear();
    root.extend(0..n as u32);
    fn find(root: &mut [u32], mut k: usize) -> usize {
        while root[k] as usize != k {
            root[k] = root[root[k] as usize];
            k = root[k] as usize;
        }
        k
    }
    fn join(root: &mut [u32], a: usize, b: usize) {
        let (a, b) = (find(root, a), find(root, b));
        root[a.max(b)] = a.min(b) as u32;
    }
    let leg = |k: usize| &legs[mine[k] as usize].leg;
    for j in 0..n {
        for i in 0..j {
            let (a, b) = (leg(i), leg(j));
            let next = a.output.mint == b.input.mint;
            let branch = a.input.mint == b.input.mint && a.output.mint == b.output.mint;
            if next || branch {
                join(root, i, j);
            }
        }
    }
    // Two routes from one mint to one mint: one route's branches.
    let ends = |root: &mut [u32], r: usize| {
        let last = (0..n).rev().find(|&k| find(root, k) == r).unwrap_or(r);
        (leg(r).input.mint, leg(last).output.mint)
    };
    for b in 0..n {
        for a in 0..b {
            let (ra, rb) = (find(root, a), find(root, b));
            if ra != rb && ra == a && rb == b && ends(root, ra) == ends(root, rb) {
                join(root, ra, rb);
            }
        }
    }
    for k in 0..n {
        let r = find(root, k) as u32;
        root[k] = r;
    }
}

/// Whether the legs `group` (indices into `legs`, in order) are one clean
/// route: each spends what the first paid in or what an earlier one paid
/// out, and each pays out what the last paid out or what a later one
/// spends; and none pays out the mint the first paid in, nor takes in the
/// one the last paid out (a loop, which would count that mint twice).
/// Legs linked otherwise (one mint split into two others, a round trip)
/// are booked a trade a leg with a quote side ([`Part::Leg`]).
fn is_route(legs: &[TradeLeg], group: &[u32]) -> bool {
    let leg = |p: usize| &legs[group[p] as usize].leg;
    let (Some(first), Some(last)) = (group.first(), group.last()) else {
        return false;
    };
    let (from, to) = (
        legs[*first as usize].leg.input.mint,
        legs[*last as usize].leg.output.mint,
    );
    (0..group.len()).all(|p| {
        let (input, output) = (leg(p).input.mint, leg(p).output.mint);
        (input == from || (0..p).any(|q| leg(q).output.mint == input))
            && (output == to || (p + 1..group.len()).any(|q| leg(q).input.mint == output))
            && output != from
            && input != to
    })
}

/// Whether the leg `mine[p]` of the route whose first leg is `first` is
/// on a cycle of the route's mints: what it pays out comes back, through
/// the route's legs, to the mint it took in.
fn on_cycle(
    legs: &[TradeLeg],
    mine: &[u32],
    root: &[u32],
    first: u32,
    p: usize,
    seen: &mut Vec<bool>,
) -> bool {
    let n = mine.len();
    let leg = |k: usize| &legs[mine[k] as usize].leg;
    let (from, to) = (leg(p).input.mint, leg(p).output.mint);
    seen.clear();
    seen.resize(n, false);
    // Each leg of the route that spends what `p` paid out, or what such a
    // leg paid out.
    let mut grew = true;
    while grew {
        grew = false;
        for q in 0..n {
            if root[q] != first || seen[q] {
                continue;
            }
            let input = leg(q).input.mint;
            if input == to || (0..n).any(|r| seen[r] && leg(r).output.mint == input) {
                seen[q] = true;
                grew = true;
            }
        }
    }
    (0..n).any(|q| seen[q] && leg(q).output.mint == from)
}

/// **Where the route `group`, which ends in `to`, is cut in two by
/// `mint`**: how many of its legs come before it. They are put first, those
/// from it after, each in their order, as two branches may have run one
/// after the other. `None` where not all of the route passes `mint`: a
/// route that splits has branches that pass a quote the others do not, and
/// a sale for it or a buy with it would be of one branch.
///
/// A mint may be passed on both sides of it (`A` to `X` to `mint` to `X` to
/// `B`): a leg that spends one then spends what its own side has left of it.
/// Where neither side has enough, it spends of both, and a branch of it
/// missed `mint`.
fn cut(
    legs: &[TradeLeg],
    group: &mut [u32],
    to: &Address,
    mint: &Address,
    seen: &mut Vec<bool>,
) -> Option<usize> {
    // The legs that spend `mint`, or what such a leg paid out.
    seen.clear();
    for p in 0..group.len() {
        let leg = |k: usize| &legs[group[k] as usize].leg;
        let (input, output) = (leg(p).input, leg(p).output.mint);
        let paid =
            |after: bool| (0..p).any(|q| seen[q] == after && leg(q).output.mint == input.mint);
        let after = if input.mint == *mint {
            true
        } else if paid(true) && paid(false) {
            // What the legs of a side were paid of it and have not spent.
            let left = |after: bool| {
                let (mut got, mut spent) = (0u128, 0u128);
                for q in (0..p).filter(|q| seen[*q] == after) {
                    if leg(q).output.mint == input.mint {
                        got += u128::from(leg(q).output.atoms);
                    }
                    if leg(q).input.mint == input.mint {
                        spent += u128::from(leg(q).input.atoms);
                    }
                }
                got.saturating_sub(spent)
            };
            let atoms = u128::from(input.atoms);
            match (left(false), left(true)) {
                (before, after) if before < atoms && after < atoms => return None,
                (before, after) if (before == atoms) != (after == atoms) => after == atoms,
                // It leads to `mint`, or from it.
                (before, after) if before >= atoms && after >= atoms => output != *mint,
                (_, after) => after >= atoms,
            }
        } else {
            paid(true)
        };
        if !after && output == *to {
            return None;
        }
        seen.push(after);
    }
    let mut before = 0;
    for p in 0..group.len() {
        if !seen[p] {
            group[before..=p].rotate_right(1);
            before += 1;
        }
    }
    (before < group.len()).then_some(before)
}

/// The rank of `mint` among the quotes: lower is more a quote.
fn rank(x: &In<'_>, mint: &Address) -> Option<usize> {
    x.decoders.quotes().iter().position(|q| q == mint)
}

/// The trades of `wallet`, whose legs are `t.group`.
fn of_wallet(x: &In<'_>, t: &mut Trades, wallet: Address, whole: Part) {
    let (Some(&first), Some(&last)) = (t.group.first(), t.group.last()) else {
        return;
    };
    let leg = |i: u32| t.legs[i as usize].leg;
    let (from, to) = (leg(first).input.mint, leg(last).output.mint);
    // One mint for itself is no swap. (A round trip is no clean route,
    // and comes here a leg at a time.)
    if from == to {
        return;
    }
    let n = t.group.len();
    if rank(x, &from).is_none() && rank(x, &to).is_none() {
        // Between two tokens: through a quote all of it passes, a sale then
        // a buy.
        let mut seen = std::mem::take(&mut t.seen);
        let through = x
            .decoders
            .quotes()
            .iter()
            .find_map(|q| Some((cut(&t.legs, &mut t.group, &to, q, &mut seen)?, *q)));
        t.seen = seen;
        if let Some((s, quote)) = through {
            push(x, t, wallet, Part::Buy, Direction::Buy, (to, quote), (s, n));
            push(
                x,
                t,
                wallet,
                Part::Sale,
                Direction::Sell,
                (from, quote),
                (0, s),
            );
            return;
        }
        // As the venues price their pools: a buy of what it ended in where
        // a leg that paid it out says its pool prices it and no leg says
        // its pool prices what it started from; else the sale of that.
        let says = |m: Address, out: bool| {
            t.group.iter().any(|&i| {
                let l = leg(i);
                l.base == Some(m) && (!out || l.output.mint == m)
            })
        };
        if says(to, true) && !says(from, false) {
            push(x, t, wallet, whole, Direction::Buy, (to, from), (0, n));
        } else {
            push(x, t, wallet, whole, Direction::Sell, (from, to), (0, n));
        }
        return;
    }
    let buys = match (rank(x, &from), rank(x, &to)) {
        (Some(f), Some(o)) => f < o,
        (Some(_), None) => true,
        _ => false,
    };
    if buys {
        push(x, t, wallet, whole, Direction::Buy, (to, from), (0, n));
    } else {
        push(x, t, wallet, whole, Direction::Sell, (from, to), (0, n));
    }
}

/// Writes the trade of `wallet` over the legs `t.group[range]`: `mints`
/// is its base and its quote.
fn push(
    x: &In<'_>,
    t: &mut Trades,
    wallet: Address,
    part: Part,
    direction: Direction,
    (base, quote): (Address, Address),
    (start, end): (usize, usize),
) {
    let Some(group) = t.group.get(start..end) else {
        return;
    };
    let legs = &t.legs;
    let of = |i: &u32| &legs[*i as usize];
    let buy = direction == Direction::Buy;
    // What the legs moved of the base and of the quote, the wallet's way.
    let sum = |input: bool, mint: Address| {
        group.iter().map(of).try_fold(0u64, |acc, l| {
            let side = if input { l.leg.input } else { l.leg.output };
            if side.mint == mint {
                acc.checked_add(side.atoms)
            } else {
                Some(acc)
            }
        })
    };
    let (Some(base_atoms), Some(quote_atoms)) = (sum(!buy, base), sum(buy, quote)) else {
        return;
    };
    if base_atoms == 0 || quote_atoms == 0 {
        return;
    }
    // The leg that moved the base, and the one that moved the quote.
    let base_leg = if buy {
        group
            .iter()
            .rev()
            .map(of)
            .find(|l| l.leg.output.mint == base)
    } else {
        group.iter().map(of).find(|l| l.leg.input.mint == base)
    };
    let quote_leg = if buy {
        group.iter().map(of).find(|l| l.leg.input.mint == quote)
    } else {
        group
            .iter()
            .rev()
            .map(of)
            .find(|l| l.leg.output.mint == quote)
    };
    let (Some(base_leg), Some(quote_leg)) = (base_leg, quote_leg) else {
        return;
    };
    let side = |l: &TradeLeg, input: bool, atoms: u64| {
        let s = if input { l.leg.input } else { l.leg.output };
        Side {
            mint: s.mint,
            atoms,
            decimals: s.decimals.or_else(|| x.decimals(&s.mint)),
            account: s.account,
        }
    };
    let mut base_side = side(base_leg, !buy, base_atoms);
    let mut quote_side = side(quote_leg, buy, quote_atoms);
    let heights = group
        .iter()
        .map(|i| x.heights(of(i).leg.at.outer))
        .fold(Heights::Given, weaker);
    // A branch is read of a whole route only: a leg of a set that is no
    // route has the other legs' moves in the wallet's balances.
    let unread = if part == Part::Whole {
        branch(x, &wallet, direction, &base_side, &quote_side)
    } else {
        None
    };
    if let Some((b, q)) = unread {
        // The legs' amounts and the gap's, which are the balances'.
        base_side.atoms = b.0;
        quote_side.atoms = q.0;
    }
    let trade = Trade {
        wallet,
        by: base_leg.by,
        direction,
        part,
        base: base_side,
        quote: quote_side,
        program: base_leg.leg.program,
        pool: base_leg.leg.pool,
        at: base_leg.leg.at,
        route: route::route(x.tx, &base_leg.leg),
        reserves: base_leg.leg.reserves_after.map(|[input, output]| {
            let (l, buys) = (&base_leg.leg, direction == Direction::Buy);
            PoolReserves {
                base: if buys { output } else { input },
                other: if buys { input } else { output },
                other_mint: if buys { l.input.mint } else { l.output.mint },
            }
        }),
        unread: unread.map(|(b, q)| Unread {
            base: b.1,
            quote: q.1,
        }),
        heights,
        legs: (t.of.len() as u32, (t.of.len() + group.len()) as u32),
    };
    t.of.extend_from_slice(group);
    t.trades.push(trade);
}

/// The weaker of two sources of heights: a guess over the logs over the
/// transaction's own.
fn weaker(a: Heights, b: Heights) -> Heights {
    let rank = |h: Heights| match h {
        Heights::Given => 0,
        Heights::Logged => 1,
        Heights::Guessed => 2,
    };
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

/// What the wallet gained of `mint` (lamports for the native mint) by
/// transfers made at the top level, or lost: its own moves, outside any
/// program's call.
fn top_level(x: &In<'_>, wallet: &Address, mint: &Address) -> i128 {
    x.transfers
        .iter()
        .filter(|t| t.by.is_none())
        .filter(|t| match t.kind {
            crate::Move::Lamports => *mint == NATIVE_MINT,
            _ => t.mint.as_ref() == Some(mint),
        })
        .map(|t| {
            let into = i128::from(t.destination_owner == Some(*wallet))
                * i128::from(t.atoms.saturating_sub(t.fee.unwrap_or(0)));
            let out_of = i128::from(t.source_owner == Some(*wallet)) * i128::from(t.atoms);
            into - out_of
        })
        .sum()
}

/// What [`branch`] finds: the net and the gap of the base, and of the
/// quote.
type Branch = ((u64, u64), (u64, u64));

/// **A branch no leg reads**, of a whole trade of `wallet`: where its
/// balances moved more of the base and more of the quote than its legs
/// did, the gap paid at the legs' rate within a quarter, and the base
/// under one and a half times the legs'. A sale split over a venue a
/// decoder reads and one it does not left the seller more proceeds than
/// the legs paid; a buy split so, more tokens than the legs gave.
///
/// A gap in one side alone is a cut, a fee or a forwarding, and no
/// branch: the trade keeps its legs' amounts. The balances and the legs
/// are compared in atoms, with no rounding: the rate's check is
/// `4 |G_q L_b - L_q G_b| <= L_q G_b`, and the band's `2 N_b < 3 L_b`.
///
fn branch(
    x: &In<'_>,
    wallet: &Address,
    direction: Direction,
    base: &Side,
    quote: &Side,
) -> Option<Branch> {
    // What the wallet's balances moved, less what it moved itself at the
    // top level (a tip, a payment to a friend): no branch runs there.
    let (b, q) = (
        x.net(wallet, &base.mint) - top_level(x, wallet, &base.mint),
        x.net(wallet, &quote.mint) - top_level(x, wallet, &quote.mint),
    );
    // The trade's way.
    let (net_b, net_q) = match direction {
        Direction::Buy => (b, -q),
        Direction::Sell => (-b, q),
    };
    let (legs_b, legs_q) = (i128::from(base.atoms), i128::from(quote.atoms));
    if net_b <= legs_b || net_q <= legs_q {
        return None;
    }
    let (gap_b, gap_q) = (
        u128::try_from(net_b - legs_b).ok()?,
        u128::try_from(net_q - legs_q).ok()?,
    );
    let (lb, lq, nb) = (
        u128::from(base.atoms),
        u128::from(quote.atoms),
        u128::try_from(net_b).ok()?,
    );
    if nb.checked_mul(2)? >= lb.checked_mul(3)? {
        return None;
    }
    let (paid, legs) = (gap_q.checked_mul(lb)?, lq.checked_mul(gap_b)?);
    if paid.abs_diff(legs).checked_mul(4)? > legs {
        return None;
    }
    Some((
        (u64::try_from(net_b).ok()?, u64::try_from(gap_b).ok()?),
        (u64::try_from(net_q).ok()?, u64::try_from(gap_q).ok()?),
    ))
}
